import { readFile } from 'node:fs/promises';

const categories = {
  ai: 'AI 软件专区', productivity: '办公效率', media: '影音图像', files: '下载与传输',
  system: '系统增强', network: '网络工具', notes: '笔记与写作', dev: '开发辅助',
};
const idPattern = /^[a-z0-9]+(?:-[a-z0-9]+)*$/;
const repoPattern = /^[a-z\d](?:[a-z\d]|-(?=[a-z\d])){0,38}\/(?!\.{1,2}$)[a-z\d._-]{1,100}$/i;
const patternKeys = ['installerX64', 'installerArm64', 'portableX64', 'portableArm64', 'gpuCudaX64', 'cpuX64'];

function check(ok, path) {
  if (!ok) throw new Error('目录字段非法或缺失 ' + path);
}

function fields(obj, path, required, optional = []) {
  check(obj && typeof obj === 'object' && !Array.isArray(obj), path);
  for (const key of required) check(Object.hasOwn(obj, key), path + '.' + key);
  for (const key of Object.keys(obj)) check(required.includes(key) || optional.includes(key), path + '.' + key);
}

function string(value, path, max = 500) {
  check(typeof value === 'string' && value.length && value.trim() === value &&
    !/[\p{Cc}\u202a-\u202e\u2066-\u2069]/u.test(value) && [...value].length <= max, path);
}

function chinese(value, path, max) {
  string(value, path, max);
  check(/\p{Script=Han}/u.test(value), path);
}

function list(values, path, min = 1, max = Infinity) {
  check(Array.isArray(values) && values.length >= min && values.length <= max &&
    new Set(values).size === values.length, path);
  for (const value of values) string(value, path, 80);
}

function unique(set, value, path) {
  check(!set.has(value), path + ' 重复 ' + value);
  set.add(value);
}

function timestamp(value, path) {
  check(Number.isSafeInteger(value) && value >= 1e12 && value <= 8640000000000000, path);
}

function strategy(s, path) {
  fields(s, path, ['preferredMode', 'assetPatterns', 'smartScreenTip'], ['executableHint']);
  const { preferredMode, assetPatterns } = s;
  check(['installer', 'portable_zip', 'portable_exe'].includes(preferredMode), path + '.preferredMode');
  check(typeof s.smartScreenTip === 'boolean', path + '.smartScreenTip');
  if ('executableHint' in s) {
    string(s.executableHint, path + '.executableHint', 255);
    check(/^[^<>:"/\\|?*]+\.exe$/i.test(s.executableHint), path + '.executableHint');
  }
  fields(assetPatterns, path + '.assetPatterns', [], patternKeys);
  for (const [key, pattern] of Object.entries(assetPatterns)) {
    const field = path + '.assetPatterns.' + key;
    string(pattern, field, 200);
    check(!/[<>:"/\\|{}]/.test(pattern.replaceAll('{version}', '')), field);
    const ext = key.startsWith('installer') ? /\.(exe|msi)$/i : /\.(exe|zip)$/i;
    check(ext.test(pattern), field);
  }
  const primary = preferredMode === 'installer' ? assetPatterns.installerX64 : assetPatterns.portableX64;
  check(primary && (preferredMode === 'installer' || primary.toLowerCase().endsWith(
    preferredMode === 'portable_zip' ? '.zip' : '.exe')), path + '.assetPatterns x64');
}

export function validateSnapshot(s, path = 'latestSnapshot') {
  fields(s, path, ['tag', 'publishedAt', 'summaryZh'], ['stars']);
  string(s.tag, path + '.tag', 200);
  check(!/[\s~^:?*[\]\\]|\.\.|@\{|^\/|\/\/|\/$/.test(s.tag), path + '.tag');
  timestamp(s.publishedAt, path + '.publishedAt');
  chinese(s.summaryZh, path + '.summaryZh', 300);
  if ('stars' in s) check(Number.isSafeInteger(s.stars) && s.stars >= 0, path + '.stars');
}

export function validateCatalog(c) {
  fields(c, 'catalog', ['schemaVersion', 'generatedAt', 'sourceRepo', 'categories', 'collections', 'apps']);
  check(c.schemaVersion === 1, 'schemaVersion');
  timestamp(c.generatedAt, 'generatedAt');
  check(c.sourceRepo === 'lkuliuying/githubsp-store', 'sourceRepo');
  const ids = Object.keys(categories);
  check(Array.isArray(c.categories) && c.categories.length === ids.length, 'categories');
  c.categories.forEach((cat, i) => {
    fields(cat, 'categories.' + i, ['id', 'name', 'highlight']);
    check(cat.id === ids[i] && cat.name === categories[cat.id] && cat.highlight === (i === 0), 'categories.' + i);
  });

  const apps = new Set(), repos = new Set(), collections = new Set();
  check(Array.isArray(c.apps) && c.apps.length, 'apps');
  for (const [i, a] of c.apps.entries()) {
    const path = 'apps.' + i;
    fields(a, path, ['id', 'repository', 'name', 'tagline', 'summary', 'category', 'tags',
      'featured', 'beginnerBadges', 'gpuHint', 'installStrategy', 'latestSnapshot'],
    ['homepage', 'alternativesForKeywords']);
    string(a.id, path + '.id', 80);
    check(idPattern.test(a.id), path + '.id');
    unique(apps, a.id, path + '.id');
    string(a.repository, path + '.repository');
    check(repoPattern.test(a.repository), path + '.repository');
    unique(repos, a.repository.toLowerCase(), path + '.repository');
    string(a.name, path + '.name', 100);
    chinese(a.tagline, path + '.tagline', 40);
    chinese(a.summary, path + '.summary');
    check(/^(?:[^。！？]+[。！？]){2,3}$/u.test(a.summary), path + '.summary');
    check(ids.includes(a.category), path + '.category');
    list(a.tags, path + '.tags', 3, 5);
    list(a.beginnerBadges, path + '.beginnerBadges');
    check(typeof a.featured === 'boolean', path + '.featured');
    check(['none', 'optional_gpu', 'recommended_vram_8g'].includes(a.gpuHint), path + '.gpuHint');
    strategy(a.installStrategy, path + '.installStrategy');
    validateSnapshot(a.latestSnapshot, path + '.latestSnapshot');
    if ('alternativesForKeywords' in a) list(a.alternativesForKeywords, path + '.alternativesForKeywords');
    if ('homepage' in a) {
      string(a.homepage, path + '.homepage');
      const url = URL.parse(a.homepage);
      check(/^https:\/\/[^\s\\@]+$/i.test(a.homepage) && url && !url.port &&
        /^(?:[a-z0-9](?:[a-z0-9-]*[a-z0-9])?\.)+[a-z]{2,}$/i.test(url.hostname) &&
        !/\.(local|internal|localhost)$/i.test(url.hostname), path + '.homepage');
    }
  }
  check(Array.isArray(c.collections) && c.collections.length >= 4, 'collections');
  for (const [i, group] of c.collections.entries()) {
    const path = 'collections.' + i;
    fields(group, path, ['id', 'title', 'description', 'badge', 'appIds']);
    string(group.id, path + '.id', 80);
    check(idPattern.test(group.id), path + '.id');
    unique(collections, group.id, path + '.id');
    for (const key of ['title', 'description', 'badge']) string(group[key], path + '.' + key);
    list(group.appIds, path + '.appIds');
    for (const id of group.appIds) check(apps.has(id), path + '.appIds ' + id);
  }
  return c;
}

export async function readCatalog(path) {
  return validateCatalog(JSON.parse(await readFile(path, 'utf8')));
}

if (import.meta.main) {
  const paths = process.argv.slice(2);
  if (!paths.length) throw new Error('用法 node validate-catalog.mjs <sources.json | index.json> ...');
  for (const path of paths) console.log(path, (await readCatalog(path)).apps.length, '款，校验通过');
}
