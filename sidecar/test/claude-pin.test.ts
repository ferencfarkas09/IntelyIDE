// The Claude CLI pin (sidecar/claude-pin, installed on servers with `npm ci --ignore-scripts`): one exact version, agreed by package.json and the
// lock file, every entry on the npm registry with a sha512, and the native binaries only as optional platform packages. See claude-pin/README.md.
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';

const sidecar = fileURLToPath(new URL('..', import.meta.url));
const json = (...p: string[]) => JSON.parse(readFileSync(path.join(sidecar, ...p), 'utf8')) as Record<string, any>;
const NAME = '@anthropic-ai/claude-code';

describe('claude-pin', () => {
  const pin = json('claude-pin', 'package.json');
  const lock = json('claude-pin', 'package-lock.json');

  it('pins exactly one package at one exact version, and the lock names the same', () => {
    expect(pin.dependencies).toEqual({ [NAME]: expect.stringMatching(/^\d+\.\d+\.\d+$/) });
    const v = pin.dependencies[NAME] as string;
    expect(lock.packages[''].dependencies).toEqual(pin.dependencies);
    expect(lock.packages[`node_modules/${NAME}`].version).toBe(v);
    expect(lock.lockfileVersion).toBe(3);
  });

  it('every lock entry has a resolved URL on the npm registry and a sha512 integrity', () => {
    const entries = Object.entries(lock.packages as Record<string, any>).filter(([k]) => k !== '');
    expect(entries.length).toBeGreaterThanOrEqual(2);
    for (const [k, e] of entries) {
      expect(e.resolved, k).toMatch(/^https:\/\/registry\.npmjs\.org\/[^\s?#]+\.tgz$/);
      expect(e.integrity, k).toMatch(/^sha512-[A-Za-z0-9+/]{86}==$/);
      expect(e.version, k).toBe(pin.dependencies[NAME]);
    }
  });

  it('the platform binaries are optional packages of the same version (the server picks its own by os, cpu and libc)', () => {
    const platform = Object.entries(lock.packages as Record<string, any>).filter(([k]) => k.startsWith(`node_modules/${NAME}-`));
    expect(platform.length).toBe(8);
    for (const [k, e] of platform) expect(e.optional, k).toBe(true);
    const names = platform.map(([k]) => k.slice(`node_modules/${NAME}-`.length)).sort();
    expect(names).toEqual(['darwin-arm64', 'darwin-x64', 'linux-arm64', 'linux-arm64-musl', 'linux-x64', 'linux-x64-musl', 'win32-arm64', 'win32-x64']);
  });

  it('is never part of the pnpm workspace or the bundled sidecar', () => {
    const ws = readFileSync(path.join(sidecar, '..', 'pnpm-workspace.yaml'), 'utf8');
    expect(ws).not.toMatch(/claude-pin/);
    expect(JSON.stringify(json('package.json'))).not.toMatch(/claude-pin/);
  });
});
