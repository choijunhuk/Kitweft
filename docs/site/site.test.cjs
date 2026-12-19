const assert = require('node:assert/strict');
const test = require('node:test');
const fs = require('node:fs');
const path = require('node:path');
const {COPY, language, platform, verifiedBuilds, recommended, compatibleBuilds} = require('./site.js');
const empty = JSON.parse(fs.readFileSync(path.join(__dirname, 'releases.json')));
const sample = {schema:1,releases:[
  {status:'published',channel:'stable',verified:true,installed:true,launched:true,platform:'macos',architecture:'universal',version:'v1.0.0',sha256:'a'.repeat(64),url:'https://github.com/example/kitweft/releases/download/v1.0.0/app.zip'},
  {status:'preview',verified:true,platform:'windows',architecture:'x64',version:'v1.0.0',sha256:'b'.repeat(64),url:'https://github.com/example/kitweft/releases/download/v1.0.0/app.zip'},
  {status:'published',verified:false,platform:'linux',architecture:'x64',version:'v1.0.0',sha256:'c'.repeat(64),url:'https://github.com/example/kitweft/releases/download/v1.0.0/app.zip'},
  {status:'published',verified:true,installed:true,launched:true,platform:'linux',architecture:'x64',version:'v1.0.0',sha256:'d'.repeat(64),url:'https://example.invalid/app.zip'}
]};
test('the limited preview is excluded from automatic channel recommendations', () => assert.deepEqual(verifiedBuilds(empty), []));
test('only published verified GitHub downloads render', () => assert.equal(verifiedBuilds(sample).length, 1));
test('unknown architecture never selects an incompatible build', () => {
  const items = verifiedBuilds(sample);
  assert.equal(recommended(items,'macos','auto')?.architecture,'universal');
  assert.equal(recommended(items,'windows','auto'),null);
  assert.equal(compatibleBuilds(items,'macos','auto').length,1);
  assert.equal(compatibleBuilds(items,'linux','auto').length,0);
});
test('English fallback and platform detection', () => {
  assert.equal(language('ko-KR'),'ko');
  assert.equal(language('zh-Hant'),'en');
  assert.equal(language('zh_TW'),'en');
  assert.equal(language('unsupported'),'en');
  assert.equal(platform('Linux armv8l Android'),'unknown');
  assert.equal(platform('iPhone like Mac OS X'),'unknown');
  assert.equal(platform('Win32'),'windows');
  assert.equal(platform('mystery'),'unknown');
});
test('all visible copy has four translations', () => {
  const html = fs.readFileSync(path.join(__dirname, 'index.html'), 'utf8');
  const keys = [...html.matchAll(/data-text="([^"]+)"/g)].map(match => match[1]);
  for (const key of keys) for (const locale of ['en','ko','ja','zh']) assert.equal(typeof COPY[locale][key], 'string', `${locale}.${key}`);
});

test('release recommendation uses verified stable version order and keeps previews selectable', () => {
  const make = (version, channel) => ({...sample.releases[0], version, channel, url:sample.releases[0].url.replace('v1.0.0',version)});
  const releases = [make('v3.0.0-beta.1','beta'),make('v1.9.0','stable'),make('v1.10.0','stable')];
  const rows = verifiedBuilds({schema:1,releases});
  assert.equal(recommended(rows,'macos','auto').version,'v1.10.0');
  assert.equal(recommended(rows,'macos','auto','beta').version,'v3.0.0-beta.1');
  assert.equal(recommended(rows,'macos','auto','nightly'),null);
  assert.equal(recommended(rows.slice(0,1),'macos','auto').channel,'beta');
  for (const override of [{installed:false},{launched:false},{version:'v4.0.0'}, {channel:'unknown'}]) {
    assert.deepEqual(verifiedBuilds({schema:1,releases:[{...releases[1],...override}]}),[]);
  }
});
test('processor requires an explicit 64-bit hint',()=>{
  const {processor}=require('./site.js');
  assert.equal(processor({architecture:'arm',bitness:'64'}),'arm64');
  assert.equal(processor({architecture:'x86',bitness:'64'}),'x64');
  assert.equal(processor({architecture:'x86',bitness:'32'}),'auto');
  assert.equal(processor({}),'auto');
});

test('desktop-mode tablets are not routed to Mac packages', () => {
  assert.equal(platform('MacIntel Macintosh', 5), 'unknown');
  assert.equal(platform('MacIntel', 0), 'macos');
});
test('version prefixes do not affect order and a final version outranks its prerelease', () => {
  const list = versions => versions.map(version => ({...sample.releases[0],version,channel:'beta'}));
  assert.equal(recommended(list(['v1.9.0','1.10.0']),'macos','auto').version,'1.10.0');
  assert.equal(recommended(list(['v3.0.0-beta.1','v3.0.0']),'macos','auto').version,'v3.0.0');
});

test('a fast CPU hint cannot announce a release error before the manifest arrives', async () => {
  const vm = require('node:vm');
  const elements = new Map();
  const element = () => ({options:[{}], textContent:'', addEventListener(){}, append(){}, replaceChildren(){}});
  const document = {
    documentElement:{}, querySelectorAll:()=>[], createElement:element,
    getElementById(id) { if (!elements.has(id)) elements.set(id,element()); return elements.get(id); },
  };
  let start, finish;
  const pending = new Promise(resolve=>{finish=resolve});
  const window = {location:{search:''}, addEventListener(_, listener){ start = listener; }};
  const navigator = {language:'ko',platform:'MacIntel',userAgentData:{getHighEntropyValues:async()=>({architecture:'arm',bitness:'64'})}};
  vm.runInNewContext(fs.readFileSync(path.join(__dirname,'site.js'),'utf8'),{document,window,navigator,URLSearchParams,URL,fetch:()=>pending});
  const loading=start();
  await new Promise(resolve=>setImmediate(resolve));
  assert.equal(document.getElementById('release-status').textContent,'');
  finish({ok:true,json:async()=>empty});
  await loading;
  assert.equal(document.getElementById('docs-link').href,'guide.html?lang=ko');
  assert.equal(document.getElementById('workspace-screen').src,'assets/workspace-ko.png');
  assert.equal(document.getElementById('workspace-screen').alt,COPY.ko.screenAlt);
  assert.equal(document.getElementById('workspace-animation').href,'assets/workspace-ko.gif');
  assert.equal(document.getElementById('release-status').textContent,COPY.ko.none);
});
test('alpha device matrix separates local installation from untested targets', () => {
  const {verificationRows} = require('./site.js');
  for (const copy of Object.values(COPY)) {
    assert.match(copy.limits, /GitHub Actions.*Xvfb/);
    const rows = verificationRows(copy);
    assert.equal(new Set(rows.map(r => r[0])).size, 13);
    assert.deepEqual(rows.filter(r => r[1] === copy.passed).map(r => r[0]), ['macOS · Apple Silicon','macOS · Intel']);
    assert.deepEqual(rows[0], ['macOS · Apple Silicon', copy.passed, copy.passed, copy.passed]);
    assert.ok(rows.slice(1).every(r => r[2] === copy.untested && r[3] === copy.untested));
    for (const family of ['Ubuntu','Debian','Fedora','Arch']) {
      for (const display of ['X11','Wayland']) assert.ok(rows.some(r => r[0] === family+' · '+display));
    }
  }
});

test('requires explicit release channel', () => {
  assert.deepEqual(verifiedBuilds({schema:1,releases:[{...sample.releases[0],channel:undefined}]}), []);
});

test('manual Mac preview links to the published asset and its release notes', () => {
  const html=fs.readFileSync(path.join(__dirname,'index.html'),'utf8');
  const base='https://github.com/choijunhuk/Kitweft/releases/';
  assert.ok(html.includes(base+'download/v0.1.0-dev.6/Kitweft-macos-universal-preview.zip'));
  assert.ok(html.includes(base+'tag/v0.1.0-dev.6'));
  assert.ok(html.includes('data-text="previewWarning"'));
});

test('manual preview links pair each native archive with its checksum outside channel selection', () => {
  const html = fs.readFileSync(path.join(__dirname, 'index.html'), 'utf8');
  for (const name of ['Kitweft-windows-x64-preview.zip', 'Kitweft-linux-x86_64-preview.tar.gz', 'kitweft-install', 'kitweft-install-linux-x86_64', 'kitweft-install-windows-x64.exe']) {
    const url = 'https://github.com/choijunhuk/Kitweft/releases/download/v0.1.0-dev.6/'+name;
    for (const suffix of ['', '.sha256']) assert.ok(html.includes('href="'+url+suffix+'"'));
  }
  for (const copy of Object.values(COPY)) assert.match(copy.manualPreview, /GitHub/);
});
