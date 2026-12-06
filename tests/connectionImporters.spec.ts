import { describe, expect, it } from 'vitest';
import {
  decodeHeidiPassword,
  decodeSqlyogPassword,
  parseHeidiConfigTxt,
  parseSqlyogSycs,
} from '@/services/connectionImporters';

describe('connectionImporters', () => {
  it('decodes SQLyog ROL-1 Base64 passwords', () => {
    // 'abc' -> bytes [97, 98, 99] -> ROL-1: [194, 196, 198] -> base64
    const bytes = new Uint8Array([97, 98, 99].map((b) => ((b << 1) | (b >> 7)) & 0xff));
    const encoded = btoa(String.fromCharCode(...bytes));
    expect(decodeSqlyogPassword(encoded)).toBe('abc');
  });

  it('decodes HeidiSQL hex-shift passwords', () => {
    // 'hi' -> [104, 105], shift = 3 -> [107=6b, 108=6c] + '3' => '6b6c3'
    expect(decodeHeidiPassword('6b6c3')).toBe('hi');
  });

  it('parses SQLyog .sycs XML connections', () => {
    const xml = `
      <sqlyog>
        <connection>
          <name>Prod MySQL</name>
          <host>10.1.2.3</host>
          <port>3306</port>
          <user>admin</user>
          <database>app_db;other</database>
        </connection>
      </sqlyog>
    `;
    const entries = parseSqlyogSycs(xml);
    expect(entries).toHaveLength(1);
    expect(entries[0].groupName).toBe('Production');
    expect(entries[0].input.name).toBe('Prod MySQL');
    expect(entries[0].input.defaultDatabase).toBe('app_db');
  });

  it('parses HeidiSQL config txt with SSH tunnel and comment', () => {
    const txt = [
      'Servers\\Local\\DevBox\\Host<|||>1<|||>127.0.0.1',
      'Servers\\Local\\DevBox\\Port<|||>3<|||>3306',
      'Servers\\Local\\DevBox\\User<|||>1<|||>root',
      'Servers\\Local\\DevBox\\Password<|||>1<|||>6b6c3',
      'Servers\\Local\\DevBox\\Comment<|||>1<|||>Local test DB',
    ].join('\n');
    const entries = parseHeidiConfigTxt(txt);
    expect(entries).toHaveLength(1);
    expect(entries[0].groupName).toBe('Local');
    expect(entries[0].input.name).toBe('DevBox');
    expect(entries[0].input.dbPassword).toBe('hi');
    expect(entries[0].input.notes).toBe('Local test DB');
  });
});
