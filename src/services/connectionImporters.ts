import type { ConnectionInput, DatabaseEngine, SshConfig } from '@/types/database';

export interface ImportedConnectionEntry {
  groupName: string;
  input: ConnectionInput;
}

function defaultSsh(): SshConfig {
  return {
    enabled: false,
    host: '',
    port: 22,
    username: '',
    authMethod: 'password',
    privateKeyPath: null,
    strictHostKeyChecking: true,
    jumpHost: null,
    jumpPort: 22,
    jumpUsername: null,
    jumpAuthMethod: 'password',
    jumpPrivateKeyPath: null,
    keepaliveSecs: 30,
  };
}

function inferGroupName(host: string, name: string): string {
  const h = host.trim().toLowerCase();
  const n = name.trim().toLowerCase();
  if (h === 'localhost' || h === '127.0.0.1' || h === '::1') return 'Localhost';
  if (n.includes('dev') || n.includes('local') || n.includes('test')) return 'Development';
  if (n.includes('stag') || n.includes('uat') || n.includes('qa')) return 'Staging';
  return 'Production';
}

function inferColor(groupName: string): string {
  const g = groupName.toLowerCase();
  if (g === 'localhost') return '#10b981';
  if (g === 'development') return '#3b82f6';
  if (g === 'staging') return '#f59e0b';
  return '#ef4444';
}

/**
 * Decodes SQLyog .sycs Base64 + 1-bit rotate-left obfuscated password.
 */
export function decodeSqlyogPassword(encoded: string): string {
  const trimmed = encoded.trim();
  if (!trimmed) return '';
  try {
    const bin = atob(trimmed);
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) {
      const b = bin.charCodeAt(i) & 0xff;
      bytes[i] = ((b >> 1) | ((b & 1) << 7)) & 0xff;
    }
    return new TextDecoder('utf-8', { fatal: false }).decode(bytes);
  } catch {
    return '';
  }
}

/**
 * Decodes HeidiSQL exported hex-shift password format.
 */
export function decodeHeidiPassword(encoded: string): string {
  const trimmed = encoded.trim();
  if (trimmed.length < 3 || trimmed.length % 2 === 0) return '';
  const shift = parseInt(trimmed[trimmed.length - 1], 16);
  if (Number.isNaN(shift)) return '';
  const hexBody = trimmed.slice(0, -1);
  const bytes: number[] = [];
  for (let i = 0; i < hexBody.length; i += 2) {
    const val = parseInt(hexBody.slice(i, i + 2), 16);
    if (Number.isNaN(val)) return '';
    bytes.push((val - shift + 256) & 0xff);
  }
  return new TextDecoder('utf-8', { fatal: false }).decode(new Uint8Array(bytes));
}

function xmlChildText(el: Element, tag: string): string {
  const node = el.getElementsByTagName(tag)[0];
  return node?.textContent?.trim() ?? '';
}

/**
 * Parses SQLyog `.sycs` XML export into PhyDS ConnectionInput entries.
 */
export function parseSqlyogSycs(xmlText: string): ImportedConnectionEntry[] {
  const parser = new DOMParser();
  const doc = parser.parseFromString(xmlText, 'application/xml');
  const nodes = Array.from(doc.getElementsByTagName('connection'));
  const results: ImportedConnectionEntry[] = [];

  for (const node of nodes) {
    const name = xmlChildText(node, 'name') || node.getAttribute('name') || '';
    const host = xmlChildText(node, 'host') || '127.0.0.1';
    if (!name && !host) continue;
    const port = parseInt(xmlChildText(node, 'port'), 10) || 3306;
    const username = xmlChildText(node, 'user') || 'root';
    const rawPwd = xmlChildText(node, 'pwd');
    const isEncrypted = xmlChildText(node, 'pwd_encrypted') !== '0';
    const dbPassword = rawPwd ? (isEncrypted ? decodeSqlyogPassword(rawPwd) : rawPwd) : null;
    const defaultDatabase = xmlChildText(node, 'database').split(';')[0]?.trim() || null;

    const sshEnabled = xmlChildText(node, 'ssh') === '1';
    const ssh = defaultSsh();
    let sshPassword: string | null = null;
    if (sshEnabled) {
      ssh.enabled = true;
      ssh.host = xmlChildText(node, 'sshhost');
      ssh.port = parseInt(xmlChildText(node, 'sshport'), 10) || 22;
      ssh.username = xmlChildText(node, 'sshuser');
      const rawSshPwd = xmlChildText(node, 'sshpwd');
      sshPassword = rawSshPwd ? decodeSqlyogPassword(rawSshPwd) : null;
      const keyPath = xmlChildText(node, 'sshprivatekey');
      if (keyPath) {
        ssh.authMethod = 'private_key';
        ssh.privateKeyPath = keyPath;
      }
    }

    const groupName = inferGroupName(host, name);
    results.push({
      groupName,
      input: {
        id: null,
        name: name || `${host}:${port}`,
        groupId: null,
        color: inferColor(groupName),
        isFavorite: false,
        engine: 'mysql',
        host,
        port,
        username,
        dbPassword,
        clearDbPassword: false,
        defaultDatabase,
        filePath: null,
        createIfMissing: true,
        sslMode: xmlChildText(node, 'ssl') === '1' ? 'require' : 'prefer',
        sslCaCertPath: null,
        charset: 'utf8mb4',
        connectTimeoutSecs: 15,
        queryTimeoutSecs: 30,
        readOnly: false,
        confirmDestructive: true,
        requiresVpn: false,
        notes: null,
        ssh,
        sshPassword,
        sshPassphrase: null,
        jumpSecret: null,
        httpTunnel: null,
        httpTunnelSecret: null,
        options: {},
      },
    });
  }

  return results;
}

function heidiNetTypeToEngine(netType: number): DatabaseEngine {
  switch (netType) {
    case 4:
    case 5:
    case 6:
      return 'mssql';
    case 7:
    case 8:
    case 9:
      return 'postgres';
    case 10:
      return 'sqlite';
    default:
      return 'mysql';
  }
}

/**
 * Parses HeidiSQL exported settings `.txt` (`Servers\...<|||>type<|||>value`).
 */
export function parseHeidiConfigTxt(txt: string): ImportedConnectionEntry[] {
  const buckets = new Map<string, Record<string, string>>();
  for (const rawLine of txt.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line.startsWith('Servers\\')) continue;
    const parts = line.split('<|||>');
    if (parts.length < 3) continue;
    const fullKey = parts[0];
    const value = parts.slice(2).join('<|||>');
    const rest = fullKey.slice('Servers\\'.length);
    const lastSlash = rest.lastIndexOf('\\');
    if (lastSlash <= 0) continue;
    const connPath = rest.slice(0, lastSlash);
    const prop = rest.slice(lastSlash + 1);
    let bag = buckets.get(connPath);
    if (!bag) {
      bag = {};
      buckets.set(connPath, bag);
    }
    bag[prop] = value;
  }

  const results: ImportedConnectionEntry[] = [];
  for (const [connPath, bag] of buckets.entries()) {
    const host = (bag['Host'] ?? '').trim();
    if (!host) continue;
    const netType = parseInt(bag['NetType'] ?? '0', 10) || 0;
    const engine = heidiNetTypeToEngine(netType);
    const defaultPort = engine === 'postgres' ? 5432 : engine === 'mssql' ? 1433 : engine === 'sqlite' ? 0 : 3306;
    const port = parseInt(bag['Port'] ?? '', 10) || defaultPort;
    const segments = connPath.split('\\').filter(Boolean);
    const name = segments[segments.length - 1] || host;
    const folderHint = segments.length > 1 ? segments[0] : '';

    const dbPassword = bag['Password'] ? decodeHeidiPassword(bag['Password']) : null;
    const ssh = defaultSsh();
    let sshPassword: string | null = null;
    const sshHost = (bag['SSHtunnelHost'] ?? '').trim();
    if (sshHost && (bag['NetType'] === '2' || bag['SSHtunnelHost'])) {
      ssh.enabled = true;
      ssh.host = sshHost;
      ssh.port =
        parseInt(bag['SSHtunnelHostPort'] ?? bag['SSHtunnelPort'] ?? '', 10) || 22;
      ssh.username = (bag['SSHtunnelUser'] ?? '').trim();
      sshPassword = bag['SSHtunnelPass'] ? decodeHeidiPassword(bag['SSHtunnelPass']) : null;
      const keyPath = (bag['SSHtunnelPrivateKey'] ?? '').trim();
      if (keyPath) {
        ssh.authMethod = 'private_key';
        ssh.privateKeyPath = keyPath;
      }
    }

    const groupName = folderHint || inferGroupName(host, name);
    const defaultDatabase = (bag['Databases'] ?? '').split(';')[0]?.trim() || null;
    const comment = (bag['Comment'] ?? '').trim() || null;

    results.push({
      groupName,
      input: {
        id: null,
        name,
        groupId: null,
        color: inferColor(groupName),
        isFavorite: false,
        engine,
        host: engine === 'sqlite' ? '' : host,
        port,
        username: (bag['User'] ?? '').trim(),
        dbPassword,
        clearDbPassword: false,
        defaultDatabase,
        filePath: engine === 'sqlite' ? host : null,
        createIfMissing: true,
        sslMode: bag['SSL_Active'] === '1' ? 'require' : 'prefer',
        sslCaCertPath: null,
        charset: engine === 'mysql' || engine === 'mariadb' ? 'utf8mb4' : null,
        connectTimeoutSecs: 15,
        queryTimeoutSecs: 30,
        readOnly: false,
        confirmDestructive: true,
        requiresVpn: false,
        notes: comment,
        ssh,
        sshPassword,
        sshPassphrase: null,
        jumpSecret: null,
        httpTunnel: null,
        httpTunnelSecret: null,
        options: {},
      },
    });
  }

  return results;
}
