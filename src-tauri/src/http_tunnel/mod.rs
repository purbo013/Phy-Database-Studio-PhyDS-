//! Hardened, zero-fingerprint HTTP Tunnel for MySQL/MariaDB and PostgreSQL.
//!
//! Security properties:
//! - End-to-end AES-256-GCM encryption for both requests and responses using a per-connection
//!   256-bit secret key stored in the OS Credential Vault.
//! - HMAC-SHA256 request authentication over `timestamp + "." + body` with ±120s replay window
//!   and server-side nonce deduplication.
//! - Server-side rate limit + lockout (5 failed attempts in 10 min -> 15 min IP lockout).
//! - Stealth 404 responses: any unauthenticated, malformed, replayed, or locked-out request
//!   receives an empty HTTP 404 with no custom headers or error banners.
//! - HTTPS is enforced by default unless the user explicitly enables `allow_insecure_http`.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use async_trait::async_trait;
use base64::Engine;
use hmac::{Hmac, Mac};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Sha256;
use tokio_util::sync::CancellationToken;

use crate::drivers::{DatabaseDriver, DriverSession};
use crate::error::{AppError, AppResult, ErrorCategory};
use crate::models::{
    ColumnInfo, ColumnMeta, ConstraintInfo, DataPage, DataPreviewRequest, DatabaseEngine,
    DatabaseItem, DriverCapabilities, ExportScope, ForeignKeyRelation, HttpTunnelConfig,
    IndexInfo, ObjectItem, QueryOptions, ResolvedConnectionConfig, SchemaExportOptions,
    SchemaItem, SchemaObjects, ServerInfo, StatementResult, TableRef, TableStructure,
};
use crate::query::{
    build_order_clause, build_where_clause, escape_sql_literal, is_select_like,
    qualified_table_name, quote_ident, split_sql_statements,
};

type HmacSha256 = Hmac<Sha256>;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeneratedHttpTunnelScript {
    pub secret_hex: String,
    pub suggested_filename: String,
    pub php_script: String,
}

/// Generates a random 256-bit (32-byte) hex secret key.
pub fn generate_tunnel_secret_hex() -> String {
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    bytes.iter().map(|b| format!("{:02x}", b)).collect()
}

fn decode_secret_hex(hex: &str) -> AppResult<[u8; 32]> {
    let clean = hex.trim();
    if clean.len() != 64 {
        return Err(AppError::validation(
            "HTTP Tunnel secret must be a 64-character hex string (256-bit key).",
        ));
    }
    let mut out = [0u8; 32];
    for i in 0..32 {
        out[i] = u8::from_str_radix(&clean[i * 2..i * 2 + 2], 16).map_err(|_| {
            AppError::validation("HTTP Tunnel secret contains non-hexadecimal characters.")
        })?;
    }
    Ok(out)
}

fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{:02x}", b)).collect()
}

/// Encrypts `plaintext` into `base64(nonce_12B || tag_16B || ciphertext)` matching PHP `openssl_encrypt('aes-256-gcm')`.
pub fn seal_frame(key: &[u8; 32], plaintext: &[u8]) -> AppResult<String> {
    let mut nonce_bytes = [0u8; 12];
    rand::rngs::OsRng.fill_bytes(&mut nonce_bytes);

    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|_| AppError::new(ErrorCategory::InternalError, "AES-256-GCM init failed"))?;
    let mut ct_and_tag = cipher
        .encrypt(Nonce::from_slice(&nonce_bytes), plaintext)
        .map_err(|_| AppError::new(ErrorCategory::InternalError, "Tunnel encryption failed"))?;

    if ct_and_tag.len() < 16 {
        return Err(AppError::new(
            ErrorCategory::InternalError,
            "Invalid GCM output length",
        ));
    }
    let split = ct_and_tag.len() - 16;
    let tag = ct_and_tag.split_off(split);
    let ct = ct_and_tag;

    let mut frame = Vec::with_capacity(12 + 16 + ct.len());
    frame.extend_from_slice(&nonce_bytes);
    frame.extend_from_slice(&tag);
    frame.extend_from_slice(&ct);

    Ok(base64::engine::general_purpose::STANDARD.encode(frame))
}

/// Decrypts `base64(nonce_12B || tag_16B || ciphertext)` returned by the PHP tunnel endpoint.
pub fn open_frame(key: &[u8; 32], b64: &str) -> AppResult<Vec<u8>> {
    let raw = base64::engine::general_purpose::STANDARD
        .decode(b64.trim())
        .map_err(|_| {
            AppError::new(
                ErrorCategory::ConnectionFailed,
                "Invalid encrypted response from HTTP Tunnel endpoint.",
            )
        })?;
    if raw.len() < 28 {
        return Err(AppError::new(
            ErrorCategory::ConnectionFailed,
            "Truncated response from HTTP Tunnel endpoint.",
        ));
    }
    let nonce = &raw[0..12];
    let tag = &raw[12..28];
    let ct = &raw[28..];

    let mut ct_and_tag = Vec::with_capacity(ct.len() + 16);
    ct_and_tag.extend_from_slice(ct);
    ct_and_tag.extend_from_slice(tag);

    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|_| AppError::new(ErrorCategory::InternalError, "AES-256-GCM init failed"))?;
    cipher
        .decrypt(Nonce::from_slice(nonce), ct_and_tag.as_ref())
        .map_err(|_| {
            AppError::new(
                ErrorCategory::AuthenticationFailed,
                "Failed to authenticate HTTP Tunnel response (mismatched secret key or corrupted payload).",
            )
        })
}

pub fn sign_request(key: &[u8; 32], ts: u64, body: &str) -> AppResult<String> {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(key)
        .map_err(|_| AppError::new(ErrorCategory::InternalError, "HMAC init failed"))?;
    mac.update(ts.to_string().as_bytes());
    mac.update(b".");
    mac.update(body.as_bytes());
    Ok(hex_encode(&mac.finalize().into_bytes()))
}

/// Generates a hardened, zero-fingerprint PHP 7.4+/8.x tunnel script supporting MySQL/MariaDB & PostgreSQL.
pub fn generate_php_tunnel_script(existing_secret_hex: Option<&str>) -> AppResult<GeneratedHttpTunnelScript> {
    let secret_hex = match existing_secret_hex.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => {
            decode_secret_hex(s)?;
            s.to_lowercase()
        }
        None => generate_tunnel_secret_hex(),
    };

    let mut rand_name = [0u8; 6];
    rand::rngs::OsRng.fill_bytes(&mut rand_name);
    let suggested_filename = format!("phyds_edge_{}.php", hex_encode(&rand_name));

    let php_script = PHP_TUNNEL_TEMPLATE.replace("__PHYDS_SECRET_HEX__", &secret_hex);

    Ok(GeneratedHttpTunnelScript {
        secret_hex,
        suggested_filename,
        php_script,
    })
}

const PHP_TUNNEL_TEMPLATE: &str = r#"<?php
/**
 * PhyDS Hardened HTTP Database Tunnel (MySQL / MariaDB / PostgreSQL)
 * Security: AES-256-GCM E2E + HMAC-SHA256 + Replay Window + Rate Limit & Lockout + Stealth 404.
 * Upload this file under a non-guessable path behind HTTPS. Never commit this file to public repos.
 */
@ini_set('display_errors', '0');
@error_reporting(0);

const PHYDS_SECRET_HEX = '__PHYDS_SECRET_HEX__';
const PHYDS_MAX_DRIFT_SECS = 120;
const PHYDS_MAX_FAILURES = 5;
const PHYDS_FAIL_WINDOW_SECS = 600;
const PHYDS_LOCKOUT_SECS = 900;
// Optional hardening: restrict client IPs (e.g. ['203.0.113.10']) or target DB hosts (e.g. ['127.0.0.1', 'localhost']).
// Empty array = allow any.
const PHYDS_ALLOWED_IPS = [];
const PHYDS_ALLOWED_DB_HOSTS = [];

function phyds_stealth_404(): void {
    if (!headers_sent()) {
        header_remove('X-Powered-By');
        http_response_code(404);
    }
    exit;
}

function phyds_client_ip(): string {
    return $_SERVER['REMOTE_ADDR'] ?? '0.0.0.0';
}

function phyds_rl_file(string $ip): string {
    return rtrim(sys_get_temp_dir(), '/\\') . DIRECTORY_SEPARATOR . 'phyds_rl_' . hash('sha256', $ip . '|' . PHYDS_SECRET_HEX) . '.json';
}

function phyds_check_lockout(string $ip): void {
    $file = phyds_rl_file($ip);
    if (!is_file($file)) return;
    $raw = @file_get_contents($file);
    $data = $raw ? @json_decode($raw, true) : null;
    if (!is_array($data)) return;
    $now = time();
    if (isset($data['locked_until']) && $data['locked_until'] > $now) {
        phyds_stealth_404();
    }
}

function phyds_record_failure(string $ip): void {
    $file = phyds_rl_file($ip);
    $now = time();
    $data = ['fails' => [], 'locked_until' => 0];
    if (is_file($file)) {
        $raw = @file_get_contents($file);
        $decoded = $raw ? @json_decode($raw, true) : null;
        if (is_array($decoded)) $data = $decoded;
    }
    $fails = array_values(array_filter($data['fails'] ?? [], function ($t) use ($now) {
        return is_int($t) && ($now - $t) <= PHYDS_FAIL_WINDOW_SECS;
    }));
    $fails[] = $now;
    $locked_until = count($fails) >= PHYDS_MAX_FAILURES ? ($now + PHYDS_LOCKOUT_SECS) : 0;
    @file_put_contents($file, json_encode(['fails' => $fails, 'locked_until' => $locked_until]), LOCK_EX);
}

function phyds_clear_failures(string $ip): void {
    $file = phyds_rl_file($ip);
    if (is_file($file)) @unlink($file);
}

function phyds_check_and_store_nonce(string $nonce): bool {
    $file = rtrim(sys_get_temp_dir(), '/\\') . DIRECTORY_SEPARATOR . 'phyds_nonces_' . substr(hash('sha256', PHYDS_SECRET_HEX), 0, 16) . '.json';
    $now = time();
    $fp = @fopen($file, 'c+');
    if (!$fp) return true;
    @flock($fp, LOCK_EX);
    $raw = stream_get_contents($fp);
    $seen = $raw ? @json_decode($raw, true) : [];
    if (!is_array($seen)) $seen = [];
    foreach ($seen as $k => $ts) {
        if (!is_int($ts) || ($now - $ts) > (PHYDS_MAX_DRIFT_SECS * 2)) {
            unset($seen[$k]);
        }
    }
    if (isset($seen[$nonce])) {
        @flock($fp, LOCK_UN);
        @fclose($fp);
        return false;
    }
    $seen[$nonce] = $now;
    ftruncate($fp, 0);
    rewind($fp);
    fwrite($fp, json_encode($seen));
    @flock($fp, LOCK_UN);
    @fclose($fp);
    return true;
}

function phyds_seal(string $key, array $payload): string {
    $json = json_encode($payload, JSON_UNESCAPED_UNICODE | JSON_INVALID_UTF8_SUBSTITUTE);
    $nonce = random_bytes(12);
    $tag = '';
    $ct = openssl_encrypt($json, 'aes-256-gcm', $key, OPENSSL_RAW_DATA, $nonce, $tag, '', 16);
    if ($ct === false) phyds_stealth_404();
    return base64_encode($nonce . $tag . $ct);
}

function phyds_open(string $key, string $b64): ?array {
    $raw = base64_decode(trim($b64), true);
    if ($raw === false || strlen($raw) < 28) return null;
    $nonce = substr($raw, 0, 12);
    $tag = substr($raw, 12, 16);
    $ct = substr($raw, 28);
    $plain = openssl_decrypt($ct, 'aes-256-gcm', $key, OPENSSL_RAW_DATA, $nonce, $tag);
    if ($plain === false) return null;
    $data = json_decode($plain, true);
    return is_array($data) ? $data : null;
}

if (($_SERVER['REQUEST_METHOD'] ?? '') !== 'POST') {
    phyds_stealth_404();
}

$ip = phyds_client_ip();
if (!empty(PHYDS_ALLOWED_IPS) && !in_array($ip, PHYDS_ALLOWED_IPS, true)) {
    phyds_stealth_404();
}
phyds_check_lockout($ip);

$key = @hex2bin(PHYDS_SECRET_HEX);
if ($key === false || strlen($key) !== 32) {
    phyds_stealth_404();
}

$tsHeader = $_SERVER['HTTP_X_PHYDS_TS'] ?? '';
$sigHeader = $_SERVER['HTTP_X_PHYDS_SIG'] ?? '';
if (!ctype_digit($tsHeader) || strlen($sigHeader) !== 64) {
    phyds_record_failure($ip);
    phyds_stealth_404();
}

$ts = (int)$tsHeader;
if (abs(time() - $ts) > PHYDS_MAX_DRIFT_SECS) {
    phyds_record_failure($ip);
    phyds_stealth_404();
}

$rawBody = file_get_contents('php://input');
if (!is_string($rawBody) || $rawBody === '') {
    phyds_record_failure($ip);
    phyds_stealth_404();
}

$expectedSig = hash_hmac('sha256', $tsHeader . '.' . $rawBody, $key);
if (!hash_equals($expectedSig, strtolower($sigHeader))) {
    phyds_record_failure($ip);
    phyds_stealth_404();
}

$req = phyds_open($key, $rawBody);
if (!$req || !isset($req['nonce']) || !is_string($req['nonce']) || strlen($req['nonce']) < 16) {
    phyds_record_failure($ip);
    phyds_stealth_404();
}

if (!phyds_check_and_store_nonce($req['nonce'])) {
    phyds_record_failure($ip);
    phyds_stealth_404();
}

phyds_clear_failures($ip);

$engine = strtolower((string)($req['engine'] ?? 'mysql'));
$db = $req['db'] ?? [];
$op = (string)($req['op'] ?? 'query');
$sql = (string)($req['sql'] ?? '');
$selectMode = !empty($req['selectMode']);

$host = (string)($db['host'] ?? '127.0.0.1');
if (!empty(PHYDS_ALLOWED_DB_HOSTS) && !in_array(strtolower($host), array_map('strtolower', PHYDS_ALLOWED_DB_HOSTS), true)) {
    phyds_stealth_404();
}
$port = (int)($db['port'] ?? ($engine === 'postgres' ? 5432 : 3306));
$user = (string)($db['user'] ?? '');
$pass = (string)($db['password'] ?? '');
$database = isset($db['database']) && $db['database'] !== '' ? (string)$db['database'] : null;
$socket = isset($db['socketPath']) && $db['socketPath'] !== '' ? (string)$db['socketPath'] : null;

$response = ['ok' => false, 'error' => 'Unknown error'];

try {
    if ($engine === 'mysql' || $engine === 'mariadb') {
        if (!class_exists('mysqli')) {
            throw new RuntimeException('PHP mysqli extension is not enabled on this server.');
        }
        mysqli_report(MYSQLI_REPORT_OFF);
        $mysqli = @new mysqli($host, $user, $pass, $database ?? '', $port, $socket ?? '');
        if ($mysqli->connect_errno) {
            throw new RuntimeException('MySQL connect failed (' . $mysqli->connect_errno . '): ' . $mysqli->connect_error);
        }
        @$mysqli->set_charset('utf8mb4');

        if ($op === 'ping') {
            $res = $mysqli->query('SELECT VERSION() AS ver, CURRENT_USER() AS usr, DATABASE() AS db');
            $row = $res ? $res->fetch_assoc() : [];
            $response = [
                'ok' => true,
                'version' => (string)($row['ver'] ?? $mysqli->server_info),
                'user' => $row['usr'] ?? $user,
                'database' => $row['db'] ?? $database,
            ];
            if ($res) $res->free();
        } else {
            $res = $mysqli->query($sql);
            if ($res === false) {
                throw new RuntimeException('MySQL error (' . $mysqli->errno . '): ' . $mysqli->error);
            }
            if ($res instanceof mysqli_result) {
                $fields = $res->fetch_fields();
                $cols = [];
                foreach ($fields as $f) {
                    $cols[] = ['name' => $f->name, 'dataType' => (string)$f->type];
                }
                $rows = [];
                while ($r = $res->fetch_row()) {
                    $rows[] = $r;
                }
                $res->free();
                $response = ['ok' => true, 'columns' => $cols, 'rows' => $rows, 'affectedRows' => count($rows), 'isQuery' => true];
            } else {
                $response = ['ok' => true, 'columns' => [], 'rows' => [], 'affectedRows' => max(0, (int)$mysqli->affected_rows), 'isQuery' => false];
            }
        }
        $mysqli->close();
    } elseif ($engine === 'postgres' || $engine === 'cockroachdb') {
        if (!class_exists('PDO') || !in_array('pgsql', PDO::getAvailableDrivers(), true)) {
            throw new RuntimeException('PHP PDO_PGSQL extension is not enabled on this server.');
        }
        $dbname = $database ?? ($engine === 'cockroachdb' ? 'defaultdb' : 'postgres');
        $dsn = sprintf('pgsql:host=%s;port=%d;dbname=%s', $host, $port, $dbname);
        $pdo = new PDO($dsn, $user, $pass, [
            PDO::ATTR_ERRMODE => PDO::ERRMODE_EXCEPTION,
            PDO::ATTR_DEFAULT_FETCH_MODE => PDO::FETCH_NUM,
        ]);
        if ($op === 'ping') {
            $row = $pdo->query('SELECT version(), current_user, current_database()')->fetch(PDO::FETCH_NUM);
            $response = [
                'ok' => true,
                'version' => (string)($row[0] ?? 'PostgreSQL'),
                'user' => $row[1] ?? $user,
                'database' => $row[2] ?? $dbname,
            ];
        } else {
            $stmt = $pdo->query($sql);
            if ($selectMode || $stmt->columnCount() > 0) {
                $colCount = $stmt->columnCount();
                $cols = [];
                for ($i = 0; $i < $colCount; $i++) {
                    $meta = $stmt->getColumnMeta($i) ?: [];
                    $cols[] = [
                        'name' => (string)($meta['name'] ?? ('col_' . $i)),
                        'dataType' => (string)($meta['native_type'] ?? 'text'),
                    ];
                }
                $rows = $stmt->fetchAll(PDO::FETCH_NUM);
                $response = ['ok' => true, 'columns' => $cols, 'rows' => $rows, 'affectedRows' => count($rows), 'isQuery' => true];
            } else {
                $response = ['ok' => true, 'columns' => [], 'rows' => [], 'affectedRows' => max(0, (int)$stmt->rowCount()), 'isQuery' => false];
            }
        }
    } else {
        throw new RuntimeException('Unsupported engine for HTTP Tunnel: ' . $engine);
    }
} catch (Throwable $e) {
    $response = ['ok' => false, 'error' => $e->getMessage()];
}

header_remove('X-Powered-By');
header('Content-Type: text/plain; charset=utf-8');
header('Cache-Control: no-store');
echo phyds_seal($key, $response);
"#;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct TunnelDbSpec<'a> {
    host: &'a str,
    port: u16,
    user: &'a str,
    password: &'a str,
    database: Option<&'a str>,
    socket_path: Option<&'a str>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct TunnelRequestPayload<'a> {
    nonce: String,
    engine: &'a str,
    db: TunnelDbSpec<'a>,
    op: &'a str,
    sql: &'a str,
    select_mode: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TunnelColumn {
    name: String,
    #[serde(default)]
    data_type: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TunnelResponsePayload {
    ok: bool,
    error: Option<String>,
    version: Option<String>,
    user: Option<String>,
    database: Option<String>,
    #[serde(default)]
    columns: Vec<TunnelColumn>,
    #[serde(default)]
    rows: Vec<Vec<Value>>,
    #[serde(default)]
    affected_rows: u64,
    #[serde(default)]
    is_query: bool,
}

fn validate_tunnel_url(cfg: &HttpTunnelConfig) -> AppResult<String> {
    let url = cfg.url.trim();
    if url.is_empty() {
        return Err(AppError::validation("HTTP Tunnel URL is required."));
    }
    let lower = url.to_lowercase();
    if lower.starts_with("https://") {
        return Ok(url.to_string());
    }
    if lower.starts_with("http://") {
        if cfg.allow_insecure_http {
            return Ok(url.to_string());
        }
        return Err(AppError::validation(
            "HTTPS is required for HTTP Tunnel. Enable 'Allow insecure HTTP' only for local/private testing.",
        ));
    }
    Err(AppError::validation(
        "HTTP Tunnel URL must start with https:// (or http:// when insecure mode is explicitly enabled).",
    ))
}

fn build_http_client(cfg: &HttpTunnelConfig) -> AppResult<reqwest::Client> {
    let timeout = Duration::from_secs(cfg.timeout_secs.clamp(5, 300) as u64);
    reqwest::Client::builder()
        .timeout(timeout)
        .danger_accept_invalid_certs(!cfg.verify_tls)
        .build()
        .map_err(|e| {
            AppError::new(ErrorCategory::ConnectionFailed, "Failed to initialize HTTP client")
                .with_detail(e.to_string())
        })
}

fn engine_wire_name(engine: DatabaseEngine) -> AppResult<&'static str> {
    match engine {
        DatabaseEngine::Mysql => Ok("mysql"),
        DatabaseEngine::Mariadb => Ok("mariadb"),
        DatabaseEngine::Postgres => Ok("postgres"),
        DatabaseEngine::Cockroachdb => Ok("cockroachdb"),
        _ => Err(AppError::unsupported(
            "HTTP Tunnel",
            "only MySQL, MariaDB, PostgreSQL, and CockroachDB are supported",
        )),
    }
}

async fn send_tunnel_rpc(
    client: &reqwest::Client,
    url: &str,
    key: &[u8; 32],
    engine: DatabaseEngine,
    db_host: &str,
    db_port: u16,
    db_user: &str,
    db_password: &str,
    database: Option<&str>,
    socket_path: Option<&str>,
    op: &str,
    sql: &str,
    select_mode: bool,
) -> AppResult<TunnelResponsePayload> {
    let mut nonce_raw = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut nonce_raw);
    let payload = TunnelRequestPayload {
        nonce: hex_encode(&nonce_raw),
        engine: engine_wire_name(engine)?,
        db: TunnelDbSpec {
            host: db_host,
            port: db_port,
            user: db_user,
            password: db_password,
            database,
            socket_path,
        },
        op,
        sql,
        select_mode,
    };
    let json_bytes = serde_json::to_vec(&payload).map_err(|e| {
        AppError::new(ErrorCategory::InternalError, "Failed to encode tunnel request")
            .with_detail(e.to_string())
    })?;
    let body = seal_frame(key, &json_bytes)?;
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| AppError::new(ErrorCategory::InternalError, "System clock error"))?
        .as_secs();
    let sig = sign_request(key, ts, &body)?;

    let resp = client
        .post(url)
        .header("X-PhyDS-Ts", ts.to_string())
        .header("X-PhyDS-Sig", sig)
        .header("Content-Type", "text/plain; charset=utf-8")
        .body(body)
        .send()
        .await
        .map_err(|e| {
            AppError::new(
                ErrorCategory::ConnectionFailed,
                "HTTP Tunnel network request failed",
            )
            .with_detail(e.to_string())
        })?;

    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(AppError::new(
            ErrorCategory::AuthenticationFailed,
            "HTTP Tunnel rejected the request (stealth 404). Verify URL, Secret Key, server clock sync, or wait if rate-limited.",
        ));
    }
    if !resp.status().is_success() {
        return Err(AppError::new(
            ErrorCategory::ConnectionFailed,
            format!("HTTP Tunnel returned HTTP {}", resp.status().as_u16()),
        ));
    }

    let resp_text = resp.text().await.map_err(|e| {
        AppError::new(
            ErrorCategory::ConnectionFailed,
            "Failed to read HTTP Tunnel response body",
        )
        .with_detail(e.to_string())
    })?;

    let plain = open_frame(key, &resp_text)?;
    let decoded: TunnelResponsePayload = serde_json::from_slice(&plain).map_err(|e| {
        AppError::new(
            ErrorCategory::InternalError,
            "Failed to decode HTTP Tunnel response JSON",
        )
        .with_detail(e.to_string())
    })?;

    if !decoded.ok {
        return Err(AppError::new(
            ErrorCategory::SqlSyntaxError,
            decoded
                .error
                .unwrap_or_else(|| "Remote database error via HTTP Tunnel".to_string()),
        ));
    }
    Ok(decoded)
}

pub struct HttpTunnelDriver;

impl HttpTunnelDriver {
    pub fn capabilities_for(engine: DatabaseEngine) -> DriverCapabilities {
        let is_pg = matches!(engine, DatabaseEngine::Postgres | DatabaseEngine::Cockroachdb);
        DriverCapabilities {
            engine,
            supports_databases: true,
            supports_schemas: is_pg,
            supports_views: true,
            supports_materialized_views: is_pg,
            supports_routines: true,
            supports_triggers: true,
            supports_sequences: is_pg,
            supports_transactions: false,
            supports_explain: true,
            supports_explain_analyze: !is_pg,
            supports_ssh_tunnel: false,
            supports_ssl: true,
            supports_users_roles: false,
            identifier_quote: if is_pg { "\"" } else { "`" }.to_string(),
        }
    }
}

#[async_trait]
impl DatabaseDriver for HttpTunnelDriver {
    fn capabilities(&self) -> DriverCapabilities {
        Self::capabilities_for(DatabaseEngine::Mysql)
    }

    async fn test_connection(&self, config: &ResolvedConnectionConfig) -> AppResult<ServerInfo> {
        let url = validate_tunnel_url(&config.profile.http_tunnel)?;
        let secret_hex = config
            .http_tunnel_secret
            .as_deref()
            .ok_or_else(|| AppError::validation("HTTP Tunnel secret key is required."))?;
        let key = decode_secret_hex(secret_hex)?;
        let client = build_http_client(&config.profile.http_tunnel)?;
        let socket = if config.profile.http_tunnel.use_socket {
            config.profile.http_tunnel.socket_path.as_deref()
        } else {
            None
        };

        let start = Instant::now();
        let res = send_tunnel_rpc(
            &client,
            &url,
            &key,
            config.profile.engine,
            &config.profile.host,
            config.profile.port,
            &config.profile.username,
            config.db_password.as_deref().unwrap_or(""),
            config.profile.default_database.as_deref(),
            socket,
            "ping",
            "",
            true,
        )
        .await?;

        Ok(ServerInfo {
            engine: config.profile.engine,
            version: res.version.unwrap_or_else(|| "HTTP Tunnel".into()),
            host_summary: format!("HTTP Tunnel → {}:{}", config.profile.host, config.profile.port),
            current_user: res.user.or_else(|| Some(config.profile.username.clone())),
            active_database: res.database.or_else(|| config.profile.default_database.clone()),
            via_ssh_tunnel: false,
            latency_ms: start.elapsed().as_millis() as u64,
            read_only: config.profile.read_only,
        })
    }

    async fn connect(
        &self,
        config: &ResolvedConnectionConfig,
    ) -> AppResult<Box<dyn DriverSession>> {
        let info = self.test_connection(config).await?;
        let url = validate_tunnel_url(&config.profile.http_tunnel)?;
        let secret_hex = config
            .http_tunnel_secret
            .as_deref()
            .ok_or_else(|| AppError::validation("HTTP Tunnel secret key is required."))?;
        let key = decode_secret_hex(secret_hex)?;
        let client = build_http_client(&config.profile.http_tunnel)?;
        let socket_path = if config.profile.http_tunnel.use_socket {
            config.profile.http_tunnel.socket_path.clone()
        } else {
            None
        };

        Ok(Box::new(HttpTunnelSession {
            engine: config.profile.engine,
            client,
            url,
            key,
            db_host: config.profile.host.clone(),
            db_port: config.profile.port,
            db_user: config.profile.username.clone(),
            db_password: config.db_password.clone().unwrap_or_default(),
            default_database: config.profile.default_database.clone(),
            socket_path,
            server_info: info,
        }))
    }
}

pub struct HttpTunnelSession {
    engine: DatabaseEngine,
    client: reqwest::Client,
    url: String,
    key: [u8; 32],
    db_host: String,
    db_port: u16,
    db_user: String,
    db_password: String,
    default_database: Option<String>,
    socket_path: Option<String>,
    server_info: ServerInfo,
}

impl HttpTunnelSession {
    fn is_pg(&self) -> bool {
        matches!(
            self.engine,
            DatabaseEngine::Postgres | DatabaseEngine::Cockroachdb
        )
    }

    async fn run_raw(
        &self,
        database: Option<&str>,
        sql: &str,
        select_mode: bool,
    ) -> AppResult<TunnelResponsePayload> {
        let db = database
            .filter(|s| !s.trim().is_empty())
            .or(self.default_database.as_deref());
        send_tunnel_rpc(
            &self.client,
            &self.url,
            &self.key,
            self.engine,
            &self.db_host,
            self.db_port,
            &self.db_user,
            &self.db_password,
            db,
            self.socket_path.as_deref(),
            "query",
            sql,
            select_mode,
        )
        .await
    }

    fn val_str(v: Option<&Value>) -> String {
        match v {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Number(n)) => n.to_string(),
            Some(Value::Bool(b)) => b.to_string(),
            _ => String::new(),
        }
    }

    fn val_opt_str(v: Option<&Value>) -> Option<String> {
        match v {
            Some(Value::Null) | None => None,
            other => Some(Self::val_str(other)),
        }
    }

    fn val_i64(v: Option<&Value>) -> Option<i64> {
        match v {
            Some(Value::Number(n)) => n.as_i64(),
            Some(Value::String(s)) => s.parse::<i64>().ok(),
            _ => None,
        }
    }
}

#[async_trait]
impl DriverSession for HttpTunnelSession {
    fn capabilities(&self) -> DriverCapabilities {
        HttpTunnelDriver::capabilities_for(self.engine)
    }

    async fn get_server_info(&self) -> AppResult<ServerInfo> {
        Ok(self.server_info.clone())
    }

    async fn list_databases(&self) -> AppResult<Vec<DatabaseItem>> {
        if self.is_pg() {
            let res = self
                .run_raw(
                    None,
                    "SELECT datname FROM pg_database WHERE datistemplate = false ORDER BY datname",
                    true,
                )
                .await?;
            Ok(res
                .rows
                .into_iter()
                .map(|r| DatabaseItem {
                    name: Self::val_str(r.first()),
                    size_bytes: None,
                    charset: None,
                })
                .collect())
        } else {
            let res = self.run_raw(None, "SHOW DATABASES", true).await?;
            Ok(res
                .rows
                .into_iter()
                .map(|r| DatabaseItem {
                    name: Self::val_str(r.first()),
                    size_bytes: None,
                    charset: None,
                })
                .collect())
        }
    }

    async fn list_schemas(&self, database: Option<&str>) -> AppResult<Vec<SchemaItem>> {
        if !self.is_pg() {
            return Ok(Vec::new());
        }
        let res = self
            .run_raw(
                database,
                "SELECT schema_name FROM information_schema.schemata WHERE schema_name NOT LIKE 'pg_%' AND schema_name <> 'information_schema' ORDER BY schema_name",
                true,
            )
            .await?;
        Ok(res
            .rows
            .into_iter()
            .map(|r| SchemaItem {
                name: Self::val_str(r.first()),
                database: database.map(|s| s.to_string()),
            })
            .collect())
    }

    async fn list_objects(
        &self,
        database: Option<&str>,
        schema: Option<&str>,
    ) -> AppResult<SchemaObjects> {
        let mut out = SchemaObjects::default();
        if self.is_pg() {
            let sch = schema.unwrap_or("public");
            let sql = format!(
                "SELECT table_name, table_type FROM information_schema.tables WHERE table_schema = {} ORDER BY table_name",
                escape_sql_literal(sch)
            );
            let res = self.run_raw(database, &sql, true).await?;
            for r in res.rows {
                let name = Self::val_str(r.first());
                let ttype = Self::val_str(r.get(1)).to_uppercase();
                let item = ObjectItem {
                    name,
                    kind: if ttype.contains("VIEW") {
                        "view".into()
                    } else {
                        "table".into()
                    },
                    database: database.map(|s| s.to_string()),
                    schema: Some(sch.to_string()),
                    row_estimate: None,
                    size_bytes: None,
                    comment: None,
                };
                if ttype.contains("VIEW") {
                    out.views.push(item);
                } else {
                    out.tables.push(item);
                }
            }
        } else {
            let db = database
                .or(schema)
                .or(self.default_database.as_deref())
                .unwrap_or("");
            let sql = format!(
                "SELECT TABLE_NAME, TABLE_TYPE, TABLE_ROWS, (DATA_LENGTH + INDEX_LENGTH) AS SIZE_BYTES, TABLE_COMMENT FROM information_schema.TABLES WHERE TABLE_SCHEMA = {} ORDER BY TABLE_NAME",
                escape_sql_literal(db)
            );
            let res = self.run_raw(Some(db), &sql, true).await?;
            for r in res.rows {
                let name = Self::val_str(r.first());
                let ttype = Self::val_str(r.get(1)).to_uppercase();
                let is_view = ttype.contains("VIEW");
                let item = ObjectItem {
                    name,
                    kind: if is_view { "view".into() } else { "table".into() },
                    database: Some(db.to_string()),
                    schema: None,
                    row_estimate: Self::val_i64(r.get(2)),
                    size_bytes: Self::val_i64(r.get(3)),
                    comment: Self::val_opt_str(r.get(4)).filter(|s| !s.is_empty()),
                };
                if is_view {
                    out.views.push(item);
                } else {
                    out.tables.push(item);
                }
            }
        }
        Ok(out)
    }

    async fn get_table_structure(&self, table: &TableRef) -> AppResult<TableStructure> {
        let mut columns = Vec::new();
        let mut pks = Vec::new();
        if self.is_pg() {
            let sch = table.schema.as_deref().unwrap_or("public");
            let pk_sql = format!(
                "SELECT kcu.column_name FROM information_schema.table_constraints tc JOIN information_schema.key_column_usage kcu ON tc.constraint_name = kcu.constraint_name AND tc.table_schema = kcu.table_schema WHERE tc.constraint_type = 'PRIMARY KEY' AND tc.table_schema = {} AND tc.table_name = {} ORDER BY kcu.ordinal_position",
                escape_sql_literal(sch),
                escape_sql_literal(&table.table)
            );
            if let Ok(pk_res) = self.run_raw(table.database.as_deref(), &pk_sql, true).await {
                for r in pk_res.rows {
                    pks.push(Self::val_str(r.first()));
                }
            }
            let col_sql = format!(
                "SELECT column_name, data_type, is_nullable, column_default, is_identity FROM information_schema.columns WHERE table_schema = {} AND table_name = {} ORDER BY ordinal_position",
                escape_sql_literal(sch),
                escape_sql_literal(&table.table)
            );
            let res = self.run_raw(table.database.as_deref(), &col_sql, true).await?;
            for (idx, r) in res.rows.into_iter().enumerate() {
                let name = Self::val_str(r.first());
                let dtype = Self::val_str(r.get(1));
                let nullable = Self::val_str(r.get(2)).eq_ignore_ascii_case("YES");
                let dflt = Self::val_opt_str(r.get(3));
                let is_ident = Self::val_str(r.get(4)).eq_ignore_ascii_case("YES")
                    || dflt
                        .as_deref()
                        .map(|d| d.to_lowercase().contains("nextval"))
                        .unwrap_or(false);
                let is_pk = pks.contains(&name);
                columns.push(ColumnInfo {
                    name,
                    data_type: dtype.clone(),
                    column_type: dtype,
                    ordinal_position: (idx + 1) as i32,
                    is_nullable: nullable,
                    default_value: dflt,
                    is_primary_key: is_pk,
                    is_auto_increment: is_ident,
                    is_generated: false,
                    character_max_length: None,
                    numeric_precision: None,
                    numeric_scale: None,
                    collation: None,
                    comment: None,
                });
            }
        } else {
            let db = table
                .database
                .as_deref()
                .or(self.default_database.as_deref())
                .unwrap_or("");
            let sql = format!(
                "SELECT COLUMN_NAME, DATA_TYPE, COLUMN_TYPE, IS_NULLABLE, COLUMN_DEFAULT, COLUMN_KEY, EXTRA, COLUMN_COMMENT, ORDINAL_POSITION FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = {} AND TABLE_NAME = {} ORDER BY ORDINAL_POSITION",
                escape_sql_literal(db),
                escape_sql_literal(&table.table)
            );
            let res = self.run_raw(Some(db), &sql, true).await?;
            for (idx, r) in res.rows.into_iter().enumerate() {
                let name = Self::val_str(r.first());
                let is_pk = Self::val_str(r.get(5)).eq_ignore_ascii_case("PRI");
                if is_pk {
                    pks.push(name.clone());
                }
                let extra = Self::val_opt_str(r.get(6));
                let is_auto = extra
                    .as_deref()
                    .map(|e| e.to_lowercase().contains("auto_increment"))
                    .unwrap_or(false);
                columns.push(ColumnInfo {
                    name,
                    data_type: Self::val_str(r.get(1)),
                    column_type: Self::val_str(r.get(2)),
                    ordinal_position: Self::val_i64(r.get(8)).unwrap_or((idx + 1) as i64) as i32,
                    is_nullable: Self::val_str(r.get(3)).eq_ignore_ascii_case("YES"),
                    default_value: Self::val_opt_str(r.get(4)),
                    is_primary_key: is_pk,
                    is_auto_increment: is_auto,
                    is_generated: false,
                    character_max_length: None,
                    numeric_precision: None,
                    numeric_scale: None,
                    collation: None,
                    comment: Self::val_opt_str(r.get(7)).filter(|s| !s.is_empty()),
                });
            }
        }
        let has_unique_identifier = !pks.is_empty();
        Ok(TableStructure {
            table: table.clone(),
            columns,
            primary_key_columns: pks,
            has_unique_identifier,
            comment: None,
        })
    }

    async fn get_table_indexes(&self, table: &TableRef) -> AppResult<Vec<IndexInfo>> {
        if self.is_pg() {
            let sch = table.schema.as_deref().unwrap_or("public");
            let sql = format!(
                r#"
                SELECT
                    i.relname AS idx_name,
                    a.attname AS col_name,
                    ix.indisunique AS is_unique,
                    ix.indisprimary AS is_primary,
                    am.amname AS idx_type
                FROM pg_class t
                JOIN pg_namespace n ON n.oid = t.relnamespace
                JOIN pg_index ix ON t.oid = ix.indrelid
                JOIN pg_class i ON i.oid = ix.indexrelid
                JOIN pg_am am ON am.oid = i.relam
                JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = ANY(ix.indkey)
                WHERE n.nspname = {} AND t.relname = {}
                ORDER BY i.relname, a.attnum
                "#,
                escape_sql_literal(sch),
                escape_sql_literal(&table.table)
            );
            let res = self.run_raw(table.database.as_deref(), &sql, true).await?;
            let mut map: std::collections::BTreeMap<String, IndexInfo> =
                std::collections::BTreeMap::new();
            for r in res.rows {
                let name = Self::val_str(r.first());
                let col = Self::val_str(r.get(1));
                let is_unique = matches!(
                    r.get(2),
                    Some(serde_json::Value::Bool(true))
                ) || Self::val_str(r.get(2)).eq_ignore_ascii_case("t")
                    || Self::val_str(r.get(2)) == "1";
                let is_primary = matches!(
                    r.get(3),
                    Some(serde_json::Value::Bool(true))
                ) || Self::val_str(r.get(3)).eq_ignore_ascii_case("t")
                    || Self::val_str(r.get(3)) == "1";
                let idx_type = Self::val_opt_str(r.get(4));
                let entry = map.entry(name.clone()).or_insert_with(|| IndexInfo {
                    name,
                    columns: Vec::new(),
                    is_unique,
                    is_primary,
                    index_type: idx_type,
                });
                if !col.is_empty() && !entry.columns.contains(&col) {
                    entry.columns.push(col);
                }
            }
            return Ok(map.into_values().collect());
        }
        let db = table
            .database
            .as_deref()
            .or(self.default_database.as_deref())
            .unwrap_or("");
        let sql = format!(
            "SELECT INDEX_NAME, COLUMN_NAME, NON_UNIQUE, INDEX_TYPE FROM information_schema.STATISTICS WHERE TABLE_SCHEMA = {} AND TABLE_NAME = {} ORDER BY INDEX_NAME, SEQ_IN_INDEX",
            escape_sql_literal(db),
            escape_sql_literal(&table.table)
        );
        let res = self.run_raw(Some(db), &sql, true).await?;
        let mut map: std::collections::BTreeMap<String, IndexInfo> =
            std::collections::BTreeMap::new();
        for r in res.rows {
            let name = Self::val_str(r.first());
            let col = Self::val_str(r.get(1));
            let non_unique = Self::val_i64(r.get(2)).unwrap_or(1);
            let idx_type = Self::val_opt_str(r.get(3));
            let entry = map.entry(name.clone()).or_insert_with(|| IndexInfo {
                is_primary: name.eq_ignore_ascii_case("PRIMARY"),
                is_unique: non_unique == 0,
                name,
                columns: Vec::new(),
                index_type: idx_type,
            });
            entry.columns.push(col);
        }
        Ok(map.into_values().collect())
    }

    async fn get_table_constraints(&self, _table: &TableRef) -> AppResult<Vec<ConstraintInfo>> {
        Ok(Vec::new())
    }

    async fn get_table_relations(&self, table: &TableRef) -> AppResult<Vec<ForeignKeyRelation>> {
        let mut map: std::collections::BTreeMap<String, ForeignKeyRelation> =
            std::collections::BTreeMap::new();
        if self.is_pg() {
            let sch = table.schema.as_deref().unwrap_or("public");
            let sql = format!(
                r#"
                SELECT
                    tc.constraint_name,
                    kcu.column_name,
                    ccu.table_schema AS tgt_schema,
                    ccu.table_name AS tgt_table,
                    ccu.column_name AS tgt_col,
                    rc.update_rule,
                    rc.delete_rule
                FROM information_schema.table_constraints tc
                JOIN information_schema.key_column_usage kcu
                    ON tc.constraint_name = kcu.constraint_name AND tc.table_schema = kcu.table_schema
                JOIN information_schema.constraint_column_usage ccu
                    ON ccu.constraint_name = tc.constraint_name AND ccu.table_schema = tc.table_schema
                LEFT JOIN information_schema.referential_constraints rc
                    ON rc.constraint_name = tc.constraint_name AND rc.constraint_schema = tc.table_schema
                WHERE tc.constraint_type = 'FOREIGN KEY'
                  AND tc.table_schema = {} AND tc.table_name = {}
                ORDER BY tc.constraint_name, kcu.ordinal_position
                "#,
                escape_sql_literal(sch),
                escape_sql_literal(&table.table)
            );
            let res = self.run_raw(table.database.as_deref(), &sql, true).await?;
            for r in res.rows {
                let cname = Self::val_str(r.first());
                let src_col = Self::val_str(r.get(1));
                let tgt_schema = Self::val_opt_str(r.get(2));
                let tgt_table = Self::val_str(r.get(3));
                let tgt_col = Self::val_str(r.get(4));
                let entry = map
                    .entry(cname.clone())
                    .or_insert_with(|| ForeignKeyRelation {
                        constraint_name: cname,
                        source_schema: Some(sch.to_string()),
                        source_table: table.table.clone(),
                        source_columns: Vec::new(),
                        target_schema: tgt_schema,
                        target_table: tgt_table,
                        target_columns: Vec::new(),
                        on_update: Self::val_opt_str(r.get(5)),
                        on_delete: Self::val_opt_str(r.get(6)),
                    });
                if !src_col.is_empty() && !entry.source_columns.contains(&src_col) {
                    entry.source_columns.push(src_col);
                }
                if !tgt_col.is_empty() && !entry.target_columns.contains(&tgt_col) {
                    entry.target_columns.push(tgt_col);
                }
            }
        } else {
            let db = table
                .database
                .as_deref()
                .or(self.default_database.as_deref())
                .unwrap_or("");
            let sql = format!(
                r#"
                SELECT
                    kcu.CONSTRAINT_NAME,
                    kcu.COLUMN_NAME,
                    kcu.REFERENCED_TABLE_SCHEMA,
                    kcu.REFERENCED_TABLE_NAME,
                    kcu.REFERENCED_COLUMN_NAME,
                    rc.UPDATE_RULE,
                    rc.DELETE_RULE
                FROM information_schema.KEY_COLUMN_USAGE kcu
                LEFT JOIN information_schema.REFERENTIAL_CONSTRAINTS rc
                    ON kcu.CONSTRAINT_SCHEMA = rc.CONSTRAINT_SCHEMA
                    AND kcu.CONSTRAINT_NAME = rc.CONSTRAINT_NAME
                WHERE kcu.TABLE_SCHEMA = {} AND kcu.TABLE_NAME = {}
                  AND kcu.REFERENCED_TABLE_NAME IS NOT NULL
                ORDER BY kcu.CONSTRAINT_NAME, kcu.ORDINAL_POSITION
                "#,
                escape_sql_literal(db),
                escape_sql_literal(&table.table)
            );
            let res = self.run_raw(Some(db), &sql, true).await?;
            for r in res.rows {
                let cname = Self::val_str(r.first());
                let src_col = Self::val_str(r.get(1));
                let tgt_schema = Self::val_opt_str(r.get(2));
                let tgt_table = Self::val_str(r.get(3));
                let tgt_col = Self::val_str(r.get(4));
                let entry = map
                    .entry(cname.clone())
                    .or_insert_with(|| ForeignKeyRelation {
                        constraint_name: cname,
                        source_schema: Some(db.to_string()),
                        source_table: table.table.clone(),
                        source_columns: Vec::new(),
                        target_schema: tgt_schema,
                        target_table: tgt_table,
                        target_columns: Vec::new(),
                        on_update: Self::val_opt_str(r.get(5)),
                        on_delete: Self::val_opt_str(r.get(6)),
                    });
                if !src_col.is_empty() {
                    entry.source_columns.push(src_col);
                }
                if !tgt_col.is_empty() {
                    entry.target_columns.push(tgt_col);
                }
            }
        }
        Ok(map.into_values().collect())
    }

    async fn preview_table_data(&self, req: &DataPreviewRequest) -> AppResult<DataPage> {
        let start = Instant::now();
        let structure = self.get_table_structure(&req.table).await?;
        let fq = qualified_table_name(&req.table, self.engine);
        let col_names: Vec<String> = structure.columns.iter().map(|c| c.name.clone()).collect();
        let where_clause = build_where_clause(
            req.filter.as_ref(),
            req.quick_search.as_deref(),
            &col_names,
            self.engine,
        )?
        .map(|w| format!(" WHERE {}", w))
        .unwrap_or_default();
        let order_clause = build_order_clause(req.sort.as_ref(), self.engine)
            .map(|o| format!(" ORDER BY {}", o))
            .unwrap_or_default();
        let page = req.page.max(1);
        let page_size = req.page_size.clamp(1, 5000);
        let offset = (page - 1) as u64 * page_size as u64;

        let count_sql = format!("SELECT COUNT(*) FROM {}{}", fq, where_clause);
        let total_rows = self
            .run_raw(req.table.database.as_deref(), &count_sql, true)
            .await
            .ok()
            .and_then(|r| r.rows.first().and_then(|row| Self::val_i64(row.first())))
            .map(|n| n.max(0) as u64);

        let data_sql = format!(
            "SELECT * FROM {}{}{} LIMIT {} OFFSET {}",
            fq, where_clause, order_clause, page_size, offset
        );
        let res = self
            .run_raw(req.table.database.as_deref(), &data_sql, true)
            .await?;

        let columns: Vec<ColumnMeta> = if !structure.columns.is_empty() {
            structure
                .columns
                .iter()
                .map(|c| ColumnMeta {
                    name: c.name.clone(),
                    data_type: c.data_type.clone(),
                })
                .collect()
        } else {
            res.columns
                .into_iter()
                .map(|c| ColumnMeta {
                    name: c.name,
                    data_type: c.data_type,
                })
                .collect()
        };

        Ok(DataPage {
            columns,
            rows: res.rows,
            page,
            page_size,
            total_rows,
            primary_keys: structure.primary_key_columns,
            has_unique_key: structure.has_unique_identifier,
            executed_sql: data_sql,
            duration_ms: start.elapsed().as_millis() as u64,
        })
    }

    async fn execute_query(
        &self,
        sql: &str,
        opts: &QueryOptions,
        cancel: CancellationToken,
    ) -> AppResult<Vec<StatementResult>> {
        let statements = split_sql_statements(sql);
        let mut results = Vec::with_capacity(statements.len());
        for (idx, stmt) in statements.into_iter().enumerate() {
            if cancel.is_cancelled() {
                return Err(AppError::new(
                    ErrorCategory::QueryCancelled,
                    "Query execution was cancelled.",
                ));
            }
            let stmt_start = Instant::now();
            let trimmed = stmt.sql.trim();
            if trimmed.is_empty() {
                continue;
            }
            let effective_sql = if opts.explain {
                format!("EXPLAIN {}", trimmed)
            } else {
                trimmed.to_string()
            };
            let select_mode = opts.explain || is_select_like(&effective_sql);
            let res = self
                .run_raw(opts.database.as_deref(), &effective_sql, select_mode)
                .await?;
            let duration_ms = stmt_start.elapsed().as_millis() as u64;
            if res.is_query || select_mode {
                let mut rows = res.rows;
                if let Some(lim) = opts.limit {
                    rows.truncate(lim as usize);
                }
                let row_count = rows.len();
                results.push(StatementResult {
                    statement_index: idx,
                    sql: effective_sql,
                    columns: res
                        .columns
                        .into_iter()
                        .map(|c| ColumnMeta {
                            name: c.name,
                            data_type: c.data_type,
                        })
                        .collect(),
                    rows,
                    affected_rows: None,
                    duration_ms,
                    message: format!("Returned {} row(s) via HTTP Tunnel", row_count),
                    is_query: true,
                });
            } else {
                results.push(StatementResult {
                    statement_index: idx,
                    sql: effective_sql,
                    columns: Vec::new(),
                    rows: Vec::new(),
                    affected_rows: Some(res.affected_rows),
                    duration_ms,
                    message: format!("Affected {} row(s) via HTTP Tunnel", res.affected_rows),
                    is_query: false,
                });
            }
        }
        Ok(results)
    }

    async fn cancel_running_query(&self) -> AppResult<()> {
        Ok(())
    }

    async fn begin_transaction(&self) -> AppResult<()> {
        Err(AppError::unsupported(
            "Manual multi-request transactions (Begin Tx)",
            "HTTP Tunnel (stateless PHP)",
        ))
    }

    async fn commit_transaction(&self) -> AppResult<()> {
        Err(AppError::unsupported(
            "Manual transactions",
            "HTTP Tunnel (stateless PHP)",
        ))
    }

    async fn rollback_transaction(&self) -> AppResult<()> {
        Err(AppError::unsupported(
            "Manual transactions",
            "HTTP Tunnel (stateless PHP)",
        ))
    }

    async fn in_transaction(&self) -> bool {
        false
    }

    async fn export_schema(
        &self,
        scope: &ExportScope,
        _opts: &SchemaExportOptions,
    ) -> AppResult<String> {
        let mut out = String::from("-- PhyDS HTTP Tunnel Schema Export\n\n");
        if self.is_pg() {
            return Ok(format!(
                "{}-- Schema DDL export over HTTP Tunnel is currently limited for PostgreSQL.\n",
                out
            ));
        }
        let db = scope
            .database
            .as_deref()
            .or(self.default_database.as_deref())
            .unwrap_or("");
        let objs = self.list_objects(Some(db), None).await?;
        for t in objs.tables {
            if !scope.tables.is_empty() && !scope.tables.contains(&t.name) {
                continue;
            }
            let show_sql = format!(
                "SHOW CREATE TABLE {}.{}",
                quote_ident(db, self.engine),
                quote_ident(&t.name, self.engine)
            );
            if let Ok(res) = self.run_raw(Some(db), &show_sql, true).await {
                if let Some(ddl) = res.rows.first().and_then(|r| Self::val_opt_str(r.get(1))) {
                    out.push_str(&ddl);
                    out.push_str(";\n\n");
                }
            }
        }
        Ok(out)
    }

    async fn disconnect(&self) -> AppResult<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seal_open_and_signature_roundtrip() {
        let hex = generate_tunnel_secret_hex();
        let key = decode_secret_hex(&hex).unwrap();
        let frame = seal_frame(&key, br#"{"ok":true,"msg":"hello"}"#).unwrap();
        let opened = open_frame(&key, &frame).unwrap();
        assert_eq!(opened, br#"{"ok":true,"msg":"hello"}"#);

        let wrong_hex = generate_tunnel_secret_hex();
        let wrong_key = decode_secret_hex(&wrong_hex).unwrap();
        assert!(open_frame(&wrong_key, &frame).is_err());

        let sig1 = sign_request(&key, 1700000000, &frame).unwrap();
        let sig2 = sign_request(&key, 1700000000, &frame).unwrap();
        assert_eq!(sig1.len(), 64);
        assert_eq!(sig1, sig2);
    }

    #[test]
    fn generates_hardened_php_script_and_enforces_https() {
        let gen = generate_php_tunnel_script(None).unwrap();
        assert_eq!(gen.secret_hex.len(), 64);
        assert!(gen.suggested_filename.starts_with("phyds_edge_"));
        assert!(gen.suggested_filename.ends_with(".php"));
        assert!(gen.php_script.contains(&gen.secret_hex));
        assert!(gen.php_script.contains("phyds_stealth_404"));
        assert!(gen.php_script.contains("PHYDS_MAX_FAILURES = 5"));
        assert!(gen.php_script.contains("aes-256-gcm"));

        let mut cfg = HttpTunnelConfig::default();
        cfg.enabled = true;
        cfg.url = "http://example.com/t.php".into();
        cfg.allow_insecure_http = false;
        assert!(validate_tunnel_url(&cfg).is_err());

        cfg.allow_insecure_http = true;
        assert!(validate_tunnel_url(&cfg).is_ok());

        cfg.url = "https://example.com/t.php".into();
        cfg.allow_insecure_http = false;
        assert!(validate_tunnel_url(&cfg).is_ok());
    }
}
