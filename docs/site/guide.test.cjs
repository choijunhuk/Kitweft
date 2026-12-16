const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const {GUIDE,SECTIONS,guideLanguage,selectedLanguage,renderGuide} = require('./guide.js');

test('all eight guide sections have complete copy in four languages', () => {
  assert.equal(SECTIONS.length,8);
  for (const lang of ['en','ko','ja','zh']) {
    const copy=GUIDE[lang];
    assert.equal(copy.sections.length,SECTIONS.length);
    assert.ok(copy.title && copy.intro && copy.footer);
    copy.sections.forEach(section => {
      assert.ok(section.title && section.body.length >= 3);
      assert.ok(section.body.every(text => text.length > 40));
    });
  }
  assert.equal(guideLanguage('zh-Hant-TW'),'en');
  assert.equal(guideLanguage('zh-Hans-CN'),'zh');
  assert.equal(selectedLanguage('?lang=ko','ja','en'),'ko');
  assert.equal(selectedLanguage('', 'ja', 'en'),'ja');
  assert.equal(selectedLanguage('','', 'unsupported'),'en');
});

test('guide, home, logo, and release boundary remain local', () => {
  const html=fs.readFileSync(path.join(__dirname,'guide.html'),'utf8');
  const home=fs.readFileSync(path.join(__dirname,'index.html'),'utf8');
  assert.match(html,/href="\.\/"/);
  assert.match(home,/href="guide\.html"/);
  for (const page of [html,home]) assert.match(page,/src="assets\/mark\.svg"/);
  assert.ok(fs.existsSync(path.join(__dirname,'assets/mark.svg')));
  assert.ok(fs.existsSync(path.join(__dirname,'assets/LICENSE')));
  assert.deepEqual(JSON.parse(fs.readFileSync(path.join(__dirname,'releases.json'))).releases,[]);
  assert.ok(GUIDE.en.sections[7].body.some(text=>text.includes('b61889a')));
});

test('rendering writes translated copy as text nodes', () => {
  class Element { constructor() { this.children=[]; this.textContent=''; } append(item) { this.children.push(item); } replaceChildren() { this.children=[]; } }
  const elements=new Map();
  const document={documentElement:{},title:'',getElementById(id) { if (!elements.has(id)) elements.set(id,new Element()); return elements.get(id); },createElement:()=>new Element()};
  renderGuide(document,'ko');
  assert.equal(document.documentElement.lang,'ko');
  assert.equal(document.getElementById('title').textContent,GUIDE.ko.title);
  assert.equal(document.getElementById('sections').children.length,SECTIONS.length);
  assert.equal(document.getElementById('topics').children[5].href,'#plugins');
  assert.equal(document.getElementById('language').value,'ko');
  assert.equal(document.getElementById('download-link').href,'./?lang=ko');
});

test('download and guide pages agree on Chinese variants', () => {
  const {language}=require('./site.js');
  for (const locale of ['zh-MO','zh_Hant_HK','zh-TW','zh-Hans-CN']) assert.equal(language(locale),guideLanguage(locale));
});
