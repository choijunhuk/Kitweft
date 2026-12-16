const COPY = {
  en: {previewScreen:"See the macOS workspace",screenAlt:"Split Rust editors and a Git terminal in Kitweft",walkthrough:"Watch file switching and Git status (GIF)",matrix:"Preview verification",platformTitle:"Platform",buildTitle:"Build",installCheck:"Install",launchTitle:"Launch",passed:"Passed",untested:"Not tested",limits:"Local build only. Minimum OS and graphics requirements remain unverified.",docs:'Documentation',channel:'Release channel',autoChannel:'Stable first',notes:'Release notes',unreachable:'Release information is unavailable. Try again later.',noMatch:'No verified build matches this selection.',preview:'Preview build',stable:'Stable release',language:'Language',eyebrow:'Developer workspace',title:'Everything you build, in one place.',intro:'Kitweft brings local projects, Git, development tools and AI coding agents into one desktop workspace.',downloadEyebrow:'Downloads',downloadTitle:'Choose your computer',osLabel:'Operating system',archLabel:'Processor',chooseOS:'Choose manually',auto:'Detect when possible',download:'Download',none:'No public builds yet',noneDetail:'The current build is a local development preview. Downloads will appear after device verification and publication.',uncertain:'Select your processor to see a compatible build.',available:'Verified public builds',manual:'The processor selector stays available when automatic detection is uncertain.',supportEyebrow:'Help',supportTitle:'Installation and verification',installTitle:'Install',installBody:'Download the build for your operating system and processor. Extract the archive and follow its included instructions.',verifyTitle:'Verify',verifyBody:'Compare the downloaded file’s SHA-256 value with the value shown beside its link.',helpTitle:'Need help?',helpBody:'The source repository and support channel will be linked when a public release is available.',footer:'Local first. Public downloads appear after verification.',checksum:'SHA-256'},
  ko: {previewScreen:"macOS 작업 화면 보기",screenAlt:"Kitweft의 Rust 분할 편집기와 Git 터미널",walkthrough:"파일 전환과 Git 상태 확인 보기 (GIF)",matrix:"미리보기 검증 현황",platformTitle:"플랫폼",buildTitle:"빌드",installCheck:"설치",launchTitle:"실행",passed:"통과",untested:"미실행",limits:"로컬 빌드 기준입니다. 최소 OS 및 그래픽 요구 사항은 아직 검증하지 않았습니다.",docs:'문서',channel:'배포 채널',autoChannel:'안정판 우선',notes:'변경 사항',unreachable:'배포 목록을 불러오지 못했습니다. 나중에 다시 확인하세요.',noMatch:'선택한 조건에 맞는 검증된 파일이 없습니다.',preview:'시험판',stable:'안정판',language:'언어',eyebrow:'개발자 작업 공간',title:'모든 개발 작업을 한곳에서.',intro:'Kitweft에서 로컬 프로젝트, Git, 개발 도구와 AI 코딩 에이전트를 관리하세요.',downloadEyebrow:'다운로드',downloadTitle:'컴퓨터 선택',osLabel:'운영체제',archLabel:'프로세서',chooseOS:'직접 선택',auto:'가능하면 자동 감지',download:'다운로드',none:'아직 공개 빌드가 없습니다',noneDetail:'현재는 로컬 개발 미리보기 단계입니다. 기기 검증과 게시가 끝난 파일만 여기에 표시합니다.',uncertain:'호환되는 파일을 보려면 프로세서를 선택하세요.',available:'검증된 공개 빌드',manual:'자동 감지가 불확실할 때는 프로세서를 직접 선택할 수 있습니다.',supportEyebrow:'도움말',supportTitle:'설치 및 검증',installTitle:'설치',installBody:'운영체제와 프로세서에 맞는 파일을 받아 압축을 풀고 동봉된 안내를 확인하세요.',verifyTitle:'검증',verifyBody:'받은 파일의 SHA-256 값을 다운로드 링크 옆의 값과 비교하세요.',helpTitle:'도움이 필요한가요?',helpBody:'공개 릴리스가 준비되면 소스 저장소와 문의 경로를 연결합니다.',footer:'로컬 우선. 검증된 공개 파일만 표시합니다.',checksum:'SHA-256'},
  ja: {previewScreen:"macOS の作業画面を見る",screenAlt:"Kitweft の分割 Rust エディターと Git ターミナル（英語画面）",walkthrough:"ファイルの切り替えと Git の状態確認（英語 GIF）",matrix:"プレビューの検証状況",platformTitle:"環境",buildTitle:"ビルド",installCheck:"インストール",launchTitle:"起動",passed:"合格",untested:"未実施",limits:"ローカルビルドの結果です。最低 OS とグラフィックス要件は未検証です。",docs:'ドキュメント',channel:'リリースチャンネル',autoChannel:'安定版を優先',notes:'リリースノート',unreachable:'配布情報を取得できません。後で再度お試しください。',noMatch:'条件に合う検証済みのファイルがありません。',preview:'プレビュー版',stable:'安定版',language:'言語',eyebrow:'開発者の作業スペース',title:'開発作業をひとつの場所に。',intro:'Kitweft はローカルプロジェクト、Git、開発ツール、AI コーディングエージェントをまとめます。',downloadEyebrow:'ダウンロード',downloadTitle:'コンピューターを選択',osLabel:'OS',archLabel:'プロセッサー',chooseOS:'手動で選択',auto:'可能なら自動検出',download:'ダウンロード',none:'公開ビルドはまだありません',noneDetail:'現在はローカル開発プレビューです。実機検証と公開を終えたファイルだけ表示します。',uncertain:'対応するビルドを見るにはプロセッサーを選択してください。',available:'検証済みの公開ビルド',manual:'自動検出が不確かな場合はプロセッサーを選択できます。',supportEyebrow:'ヘルプ',supportTitle:'インストールと検証',installTitle:'インストール',installBody:'OS とプロセッサーに合うファイルを取得し、展開して付属の説明を確認してください。',verifyTitle:'検証',verifyBody:'取得したファイルの SHA-256 値をリンク横の値と比較してください。',helpTitle:'お困りですか？',helpBody:'公開リリース後にソースと問い合わせ先を掲載します。',footer:'ローカル優先。検証済みの公開ファイルのみ表示します。',checksum:'SHA-256'},
  zh: {previewScreen:"查看 macOS 工作区",screenAlt:"Kitweft 并排显示 Rust 编辑器和 Git 终端（英语界面）",walkthrough:"查看文件切换和 Git 状态检查（英文 GIF）",matrix:"预览版验证状态",platformTitle:"平台",buildTitle:"构建",installCheck:"安装",launchTitle:"启动",passed:"通过",untested:"未测试",limits:"仅显示本地构建结果。最低系统和图形要求尚未验证。",docs:'文档',channel:'发布通道',autoChannel:'优先稳定版',notes:'发行说明',unreachable:'无法读取发布信息，请稍后重试。',noMatch:'没有符合此条件且已验证的版本。',preview:'预览版',stable:'稳定版',language:'语言',eyebrow:'开发者工作区',title:'所有开发工作，尽在一处。',intro:'Kitweft 集中管理本地项目、Git、开发工具和 AI 编码代理。',downloadEyebrow:'下载',downloadTitle:'选择您的电脑',osLabel:'操作系统',archLabel:'处理器',chooseOS:'手动选择',auto:'尽可能自动检测',download:'下载',none:'目前没有公开版本',noneDetail:'当前仍是本地开发预览版。这里只显示经过设备验证并发布的文件。',uncertain:'请选择处理器以查看兼容版本。',available:'已验证的公开版本',manual:'无法确定自动检测结果时，可以手动选择处理器。',supportEyebrow:'帮助',supportTitle:'安装与验证',installTitle:'安装',installBody:'下载适合操作系统和处理器的文件，解压后阅读附带说明。',verifyTitle:'验证',verifyBody:'将下载文件的 SHA-256 与链接旁的值进行比较。',helpTitle:'需要帮助？',helpBody:'公开发布后会提供源码仓库和支持渠道的链接。',footer:'本地优先。只显示已验证的公开文件。',checksum:'SHA-256'}
};

function language(code) {
  const lower = String(code || '').toLowerCase();
  if (/^zh[-_](?:tw|hk|mo|hant)/.test(lower)) return 'en';
  const primary = lower.split(/[-_]/)[0];
  return Object.hasOwn(COPY, primary) ? primary : 'en';
}

function platform(value, touchPoints = 0) {
  const text = String(value || '').toLowerCase();
  if (/android|iphone|ipad|ipod/.test(text)) return 'unknown';
  if (text.includes('mac')) return touchPoints > 1 ? 'unknown' : 'macos';
  if (text.includes('win')) return 'windows';
  if (text.includes('linux')) return 'linux';
  return 'unknown';
}

function verifiedBuilds(data) {
  if (data?.schema !== 1 || !Array.isArray(data.releases)) return [];
  return data.releases.filter(item => {
    if (item?.status !== 'published' || item.verified !== true || item.installed !== true || item.launched !== true) return false;
    const channel = item.channel;
    if (!['stable','beta','nightly'].includes(channel)) return false;
    if (typeof item.version !== 'string' || typeof item.sha256 !== 'string' || typeof item.url !== 'string') return false;
    if (channel === 'stable' && !/^v?\d+\.\d+\.\d+$/.test(item.version)) return false;
    if (!['macos','windows','linux'].includes(item.platform) || !['x64','arm64','universal'].includes(item.architecture) || (item.architecture === 'universal' && item.platform !== 'macos')) return false;
    if (!/^v?\d+\.\d+\.\d+(?:-[A-Za-z0-9]+(?:[.][A-Za-z0-9]+)*)?$/.test(item.version || '') || !/^[a-f0-9]{64}$/i.test(item.sha256 || '')) return false;
    try {
      const url = new URL(item.url);
      return url.protocol === 'https:' && url.hostname === 'github.com' && !url.username && !url.password && !url.search && !url.hash && !url.port
        && /^\/[a-zA-Z0-9_.-]+\/[a-zA-Z0-9_.-]+\/releases\/download\/[^/]+\/[a-zA-Z0-9_.-]+$/.test(url.pathname)
        && url.pathname.split('/')[5] === item.version;
    } catch { return false; }
  });
}

function releaseOrder(a, b) {
  const rank = {stable:0,beta:1,nightly:2};
  const priority = rank[a.channel || 'stable'] - rank[b.channel || 'stable'];
  if (priority) return priority;
  const parts = version => version.replace(/^v/, '').split('-', 2);
  const [left, leftSuffix] = parts(a.version);
  const [right, rightSuffix] = parts(b.version);
  const main = right.localeCompare(left, 'en', {numeric:true});
  if (main) return main;
  if (!leftSuffix || !rightSuffix) return Number(Boolean(leftSuffix)) - Number(Boolean(rightSuffix));
  return rightSuffix.localeCompare(leftSuffix, 'en', {numeric:true});
}

function recommended(builds, selectedPlatform, architecture, channel='auto') {
  return compatibleBuilds(builds, selectedPlatform, architecture, channel)[0] || null;
}

function compatibleBuilds(builds, selectedPlatform, architecture, channel='auto') {
  return builds.filter(item => item.platform === selectedPlatform &&
    (channel === 'auto' || channel === (item.channel || 'stable')) &&
    (item.architecture === 'universal' || architecture !== 'auto' && item.architecture === architecture))
    .sort(releaseOrder);
}

function processor(hints) {
  if (hints?.bitness !== '64') return 'auto';
  if (hints.architecture === 'arm') return 'arm64';
  if (hints.architecture === 'x86') return 'x64';
  return 'auto';
}

function addText(parent, tag, value, className) {
  const node = document.createElement(tag);
  node.textContent = value;
  if (className) node.className = className;
  parent.append(node);
  return node;
}

// Local evidence only. Never use these rows to authorize downloads.
function verificationRows(copy) {
  const platforms = [
    'macOS · Apple Silicon', 'macOS · Intel',
    'Windows 10 · x64', 'Windows 11 · x64', 'Windows 11 · ARM64',
    ...['Ubuntu','Debian','Fedora','Arch'].flatMap(os =>
      ['Wayland','X11'].map(display => os+' · '+display))
  ];
  return platforms.map(name => {
    const tested = name === 'macOS · Apple Silicon' ? copy.passed : copy.untested;
    return [name, name.startsWith('macOS ·') ? copy.passed : copy.untested, tested, tested];
  });
}

async function start() {
  const query = new URLSearchParams(window.location.search);
  let stored;
  try { stored = window.localStorage.getItem('kitweft-language'); } catch {}
  const lang = language(query.get('lang') || stored || navigator.language);
  const copy = COPY[lang];
  const body = document.getElementById('verification-rows');
  body.replaceChildren();
  for (const [platformName, ...results] of verificationRows(copy)) {
    const row = addText(body, 'tr', '');
    addText(row, 'th', platformName).scope = 'row';
    for (const status of results) addText(row, 'td', status);
  }
  document.getElementById('docs-link').href = `guide.html?lang=${encodeURIComponent(lang)}`;
  document.documentElement.lang = lang;
  const example = lang === 'ko' ? 'ko' : 'en';
  const screen = document.getElementById('workspace-screen');
  screen.alt = copy.screenAlt;
  screen.src = `assets/workspace-${example}.png`;
  document.getElementById('workspace-animation').href = `assets/workspace-${example}.gif`;
  document.title = `Kitweft — ${copy.downloadEyebrow}`;
  for (const element of document.querySelectorAll('[data-text]')) element.textContent = copy[element.dataset.text];
  const languageSelect = document.getElementById('language');
  languageSelect.value = lang;
  languageSelect.addEventListener('change', () => {
    try { window.localStorage.setItem('kitweft-language', languageSelect.value); } catch {}
    window.location.search = `?lang=${encodeURIComponent(languageSelect.value)}`;
  });
  const platformSelect = document.getElementById('platform');
  const archSelect = document.getElementById('architecture');
  platformSelect.options[0].textContent = copy.chooseOS;
  archSelect.options[0].textContent = copy.auto;
  platformSelect.value = platform([navigator.userAgentData?.platform, navigator.platform, navigator.userAgent].join(" "), navigator.maxTouchPoints);
  const channelSelect = document.getElementById('channel');
  let builds = [];
  let loaded = false;
  let settled = false;
  let manuallySelected = false;
  archSelect.addEventListener('change', () => { manuallySelected = true; });
  platformSelect.addEventListener('change', () => { manuallySelected = true; archSelect.value = 'auto'; });
  const hints = navigator.userAgentData;
  if (typeof hints?.getHighEntropyValues === 'function') {
    hints.getHighEntropyValues(['architecture','bitness']).then(info => {
      if (!manuallySelected) {
        archSelect.value = processor(info);
        render();
      }
    }).catch(() => {});
  }
  try {
    const response = await fetch('releases.json', {cache:'no-store'});
    if (response.ok) {
      const manifest = await response.json();
      loaded = manifest?.schema === 1 && Array.isArray(manifest.releases);
      builds = verifiedBuilds(manifest);
    }
  } catch {} finally { settled = true; }
  function render() {
    if (!settled) return;
    const selectedPlatform = platformSelect.value;
    const selectedArch = archSelect.value;
    const channel = channelSelect.value;
    const available = builds.filter(item => item.platform === selectedPlatform && (channel === 'auto' || (item.channel || 'stable') === channel));
    const compatible = compatibleBuilds(builds, selectedPlatform, selectedArch, channel);
    const suggestion = recommended(available, selectedPlatform, selectedArch);
    const status = document.getElementById('release-status');
    const recommendation = document.getElementById('recommendation');
    const list = document.getElementById('builds');
    recommendation.replaceChildren();
    list.replaceChildren();
    if (!loaded) {
      status.textContent = copy.unreachable;
      addText(recommendation, 'strong', copy.unreachable);
      return;
    }
    status.textContent = available.length ? copy.available : (builds.length ? copy.noMatch : copy.none);
    if (!available.length) {
      addText(recommendation, 'strong', builds.length ? copy.noMatch : copy.none);
      if (!builds.length) addText(recommendation, 'p', copy.noneDetail);
      return;
    }
    if (!suggestion) {
      addText(recommendation, 'strong', selectedArch === 'auto' ? copy.uncertain : copy.noMatch);
    } else {
      addText(recommendation, 'strong', `${suggestion.platform} · ${suggestion.architecture} · ${suggestion.version}`);
      addText(recommendation, 'p', (suggestion.channel || 'stable') === 'stable' ? copy.stable : copy.preview);
    }
    for (const item of compatible) {
      const card = document.createElement('article');
      card.className = 'build';
      const heading = addText(card, 'h3', `${item.platform} · ${item.architecture} · ${item.version}`);
      heading.className = 'build-head';
      const link = document.createElement('a');
      link.href = item.url;
      link.rel = 'noopener noreferrer';
      link.textContent = copy.download;
      card.append(link);
      const notes = document.createElement('a');
      notes.href = item.url.replace(/\/download\/[^/]+\/[^/]+$/, '/tag/' + item.version);
      notes.className = 'notes';
      notes.textContent = copy.notes;
      card.append(notes);
      addText(card, 'p', `${copy.checksum}  ${item.sha256}`, 'checksum');
      list.append(card);
    }
  }
  channelSelect.addEventListener('change', render);
  platformSelect.addEventListener('change', render);
  archSelect.addEventListener('change', render);
  render();
}

if (typeof module !== 'undefined') module.exports = {verificationRows,processor, COPY, language, platform, verifiedBuilds, recommended, compatibleBuilds};
if (typeof window !== 'undefined') window.addEventListener('DOMContentLoaded', start);
