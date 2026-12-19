import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtemp, readFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { matchesPattern, syncCatalog } from './sync-catalog.mjs';
import { readCatalog, validateCatalog } from './validate-catalog.mjs';

const sources = await readCatalog(new URL('./sources.json', import.meta.url));

test('首批清单覆盖八类，合集引用有效', () => {
  assert.equal(sources.apps.length, 40);
  assert.ok(sources.apps.filter(a => a.category === 'ai').length >= 10);
  assert.equal(new Set(sources.apps.map(a => a.category)).size, 8);
  assert.ok(sources.collections.length >= 4);
});

test('拒绝缺失、未知、危险或冲突的字段', () => {
  for (const mutate of [
    c => delete c.generatedAt,
    c => c.schemaVersion = 2,
    c => c.sourceRepo = 'other/store',
    c => c.categories.reverse(),
    c => c.categories[0].highlight = false,
    c => c.apps[1].repository = c.apps[0].repository.toUpperCase(),
    c => c.collections[1].id = c.collections[0].id,
    c => c.collections[0].appIds.push('missing'),
    c => c.collections[0].appIds.push(c.collections[0].appIds[0]),
    (c, a) => a.id = c.apps[1].id,
    (c, a) => a.id = 'A--B',
    (c, a) => a.category = 'unknown',
    (c, a) => a.repository = 'foo/..',
    (c, a) => a.repository = 'github.com/foo/bar',
    (c, a) => a.repository = 'foo--test/bar',
    (c, a) => a.featured = 1,
    (c, a) => a.tagline = '字'.repeat(41),
    (c, a) => a.tags = ['甲', '乙'],
    (c, a) => a.summary = '只有一句。',
    (c, a) => a.gpuHint = 'cuda',
    (c, a) => a.installStrategy.assetPatterns = {},
    (c, a) => a.installStrategy.assetPatterns.installerX64 = '../*.exe',
    (c, a) => a.installStrategy.executableHint = 'cmd.exe /c test',
    (c, a) => delete a.installStrategy.smartScreenTip,
    (c, a) => a.latestSnapshot.publishedAt = 1700000000,
    (c, a) => a.latestSnapshot.stars = -1,
    (c, a) => a.downloadUrl = 'https://example.org/a.exe',
    ...['javascript:alert(1)', 'file:///etc/hosts', 'http://example.org', 'https://127.0.0.1',
      'https://user:pass@example.org', 'https://localhost'].map(url => (c, a) => a.homepage = url),
  ]) {
    const c = structuredClone(sources);
    mutate(c, c.apps[0]);
    assert.throws(() => validateCatalog(c), /目录字段/, String(mutate));
  }
});

test('完整附件名、大小写、星号、单字符及两种版本写法', () => {
  const rule = 'Tool-*-{version}-x?4.exe';
  for (const name of ['Tool-Win-v1.2-x64.exe', 'tool--1.2-X64.EXE', 'tool-Win-1.2-x图4.exe']) {
    assert.ok(matchesPattern(rule, name, 'v1.2'));
  }
  for (const name of ['Tool-win-1X2-x64.exe', 'tool--1.2-x4.exe', 'Tool-win-1.2-x64.exe.sig']) {
    assert.equal(matchesPattern(rule, name, 'V1.2'), false);
  }
  assert.ok(matchesPattern('a*b*c*', 'abbc', 'v1'));
});

test('离线 CLI 不读 previous，内置目录与清单逐字节一致', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'store-bot-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const output = join(dir, 'nested', 'index.json');
  execFileSync(process.execPath, [join(import.meta.dirname, 'sync-catalog.mjs'), '--offline-build',
    '--sources', join(import.meta.dirname, 'sources.json'), '--output', output, '--previous', join(dir, 'missing')]);
  assert.deepEqual(await readCatalog(output), sources);
  assert.deepEqual(await readFile(output), await readFile(new URL('../../core/assets/bundled-store-index.json', import.meta.url)));
});

const env = { GITHUB_TOKEN: 'gh-test', AI_API_BASE: 'https://example.org/v1/',
  AI_API_KEY: 'ai-test', AI_MODEL: 'test' };

async function run({ tag = 'v3', name = 'tool-3-x64.exe', release = {}, stars = 12,
  fail, ai = '新增导出功能。修复了闪退问题。', config = env, moved = false } = {}) {
  const c = structuredClone(sources);
  c.apps = [c.apps[0]];
  const app = c.apps[0];
  for (const group of c.collections) group.appIds = [app.id];
  app.installStrategy.assetPatterns = { installerX64: 'tool-{version}-*.exe' };
  const previous = structuredClone(c);
  if (moved) previous.apps[0].repository = 'org/different';
  const saved = { ...app.latestSnapshot, tag: 'v2', stars: 10, summaryZh: '旧版快照。' };
  previous.apps[0].latestSnapshot = saved;
  const requests = [], warnings = [];
  const catalog = await syncCatalog(c, { previous, env: config, warn: msg => warnings.push(msg),
    http: async (url, options) => {
      requests.push([url, options]);
      if (url.endsWith('/releases/latest')) {
        if (fail === 'release') throw new Error('HTTP 403');
        return { tag_name: tag, published_at: '2026-11-12T12:00:00Z', body: 'Added export. Fixed crash.',
          assets: [{ state: 'uploaded', size: 42, name }], ...release };
      }
      if (url.startsWith('https://api.github.com/')) {
        if (fail === 'stars') throw new Error('HTTP 502');
        return { stargazers_count: stars };
      }
      if (fail === 'ai') throw new Error('AI timeout');
      return { choices: [{ message: { content: ai } }] };
    } });
  return { snapshot: catalog.apps[0].latestSnapshot, saved, requests, warnings };
}

test('请求失败、无主包、非正式发布或字段异常时保留整条旧快照', async () => {
  for (const options of [{ fail: 'release' }, { fail: 'stars' }, { name: 'tool-3-linux.exe' },
    { name: 'tool-3-arm64.exe' }, { name: 'source.zip' }, { release: { draft: true } },
    { release: { prerelease: true } }, { release: { published_at: 'bad' } }, { stars: -1 }]) {
    const { snapshot, saved, warnings, requests } = await run(options);
    assert.deepEqual(snapshot, saved);
    assert.equal(warnings.length, 1);
    assert.ok(warnings[0].includes(sources.apps[0].repository));
    assert.ok(requests.length <= 2);
  }
  const moved = await run({ moved: true, fail: 'release' });
  assert.deepEqual(moved.snapshot, sources.apps[0].latestSnapshot);
});

test('同标签刷新星数但保留摘要，换标签只调用一次模型且隔离凭据', async () => {
  const same = await run({ tag: 'v2', name: 'tool-2-x64.exe' });
  assert.equal(same.snapshot.stars, 12);
  assert.equal(same.snapshot.summaryZh, same.saved.summaryZh);
  assert.equal(same.requests.length, 2);
  const { requests, snapshot, warnings } = await run();
  assert.deepEqual(warnings, []);
  assert.equal(requests.length, 3);
  assert.equal(requests[0][1].headers.Authorization, 'Bearer gh-test');
  assert.equal(requests[2][0], 'https://example.org/v1/chat/completions');
  assert.equal(requests[2][1].headers.Authorization, 'Bearer ai-test');
  assert.equal(JSON.parse(requests[2][1].body).model, 'test');
  assert.equal(snapshot.tag, 'v3');
  assert.equal(snapshot.summaryZh, '新增导出功能。修复了闪退问题。');
});

test('整轮限流时逐项告警，不覆盖已有快照或刷新目录时间', async () => {
  const previous = structuredClone(sources);
  previous.apps[0].latestSnapshot.stars = 123;
  const warnings = [];
  const result = await syncCatalog(sources, {
    previous, env: {}, warn: msg => warnings.push(msg),
    http: async () => { throw new Error('HTTP 429'); },
  });
  assert.equal(warnings.length, sources.apps.length);
  assert.deepEqual(result, previous);
});

test('模型缺配置、超时或输出不合规仍发布新快照', async () => {
  for (const options of [{ config: {} }, { fail: 'ai' }, { ai: 'Invalid' }, { ai: '点击这里。https://example.org 下载。' }]) {
    const { snapshot, requests } = await run(options);
    assert.equal(snapshot.tag, 'v3');
    assert.match(snapshot.summaryZh, /问题修复.*新功能/);
    if (options.config) assert.equal(requests.length, 2);
  }
});
