'use strict';
// All copy is static and rendered with textContent. Links stay inside this site.
const SECTIONS = [
  'start', 'projects', 'agents', 'recovery', 'developer', 'plugins', 'api', 'changes'
];
const GUIDE = {
  en: {
    download:'Downloads', language:'Language', eyebrow:'Documentation', title:'Kitweft guide',
    intro:'Kitweft v0.1.0-dev.6 is a limited preview for Mac, Windows and Linux. The Mac app is ad hoc signed without Apple notarization. macOS may block launch.',
    footer:'Local-first development preview.',
    sections:[
      {title:'Get started',body:[
        'Open a local folder or pass its path when starting the development build. Kitweft works with Git repositories and ordinary folders. Projects scans the selected root and lets you group, tag, archive or reconnect saved project records.',
        'Open a UTF-8 file in the native editor. Save with Cmd/Ctrl+S. Undo and redo use the usual platform shortcuts. Unsaved drafts are not restored after a restart. Remember tabs stores saved file paths only.',
        'Choose Trust & inspect Git only for a repository you trust. Git can run configured filters. Review the diff and staged content before committing or pushing.'
      ]},
      {title:'Projects, Git and services',body:[
        'Use Projects to find workspaces, see stack hints and measure file and cache size. Scans omit hidden, linked and generated trees by default. Reconnect restores saved notes and groups when a folder moves.',
        'Git actions have explicit review steps. Worktrees keep parallel edits separate. An integration test uses a temporary worktree and identifies the exact branch commits it tested.',
        'Services can start reviewed foreground commands. Worktree service plans allocate separate local data, cache and temporary directories and a loopback port. These directories are organizational boundaries, not an OS sandbox. A service must be stopped before its worktree is removed.'
      ]},
      {title:'AI agents and usage',body:[
        'Connect installed Codex, Claude Code, Gemini CLI, OpenCode, Aider or a local model through their supported adapters. Availability and account authorization depend on each installed tool. Kitweft does not create an account or buy usage.',
        'Role profiles and Mission control connect tasks, sessions, logs and review evidence. An agent result, a passing test, a merge and a deployment are separate events.',
        'Usage shows locally observed requests, tokens and cost when supplied. A recommendation checks recent local records and recorded spending caps. Provider-side quotas and in-flight charges remain unknown. Review permissions before sending project data to another provider.'
      ]},
      {title:'Back up and recover',body:[
        'Backups can save selected project groups, editor paths and project notes locally. Identical consecutive selected snapshots reuse the latest local snapshot. A separate shareable backup excludes private project notes.',
        'Before a future update, review the local data format and create a safety checkpoint. The checkpoint excludes extension settings, usage records, search indexes, transcripts and OS secrets. It is not a complete application rollback.',
        'To recover, enter a local snapshot ID and preview one settings file. Restore rejects a file that changed after preview. Existing bytes are retained in a separate recovery file. Other settings files remain untouched.'
      ]},
      {title:'Develop Kitweft',body:[
        'The desktop and core crates form a Rust workspace. Use the pinned toolchain and native operating-system build prerequisites. Run cargo test --locked -p kitweft-core for core logic and cargo check --locked -p kitweft-desktop for a headless desktop compile.',
        'cargo xtask check runs formatting, strict Clippy, headless tests and a native build. It does not prove window behavior. cargo xtask package creates local preview archives, installers and checksums. Device installation and input testing are separate release checks.',
        'The preview is a manual download. Automatic update channels remain empty pending wider verification.'
      ]},
      {title:'External tools and plugin manifests',body:[
        'Built-in adapters discover installed programs. A custom adapter contains a name, absolute executable path and literal arguments. Preview the executable and resolved arguments before each launch. A repository file is never executed during discovery.',
        'Versioned declarative adapter manifests use schema 1 with name, publisher, version, executable, arguments and unsigned:true. Import shows provenance and changes before confirmation. Changing executable or arguments requires another approval. Export creates a new file without credentials.',
        'Review the publisher and requested permissions before importing. Manual and project MCP registrations pin the executable digest. Verify the new file before accepting a change.'
      ]},
      {title:'Rust API reference',body:[
        'The core crate is an internal Rust API and has no stability guarantee yet. extensions::preview_import checks an unsigned manifest. extensions::apply_import rechecks the manifest and local registration before saving. extensions::export_manifest writes a new declarative file.',
        'backups::create_selected saves an allowed file subset and reports whether a local snapshot was reused. updates::eligibility checks known local settings formats. updates::checkpoint creates a reviewed local backup. updates::preview_recovery and restore_recovery operate on one settings file.',
        'search_index::update builds a bounded opt-in hashed candidate index. search_index::query verifies candidate hits against current files. supervisor::status_at and stop_at use a run identity and cooperative request. No function accepts a PID from a saved record as authority to signal another process.'
      ]},
      {title:'Development changelog',body:[
        '2026-12-19 · v0.1.0-dev.6 · Search for MCP to register a local server, or compare two PNGs using Craft Anything. Editing works without Git.',
        '2026-12-19 · v0.1.0-dev.5 · Open projects in separate windows, copy full AI replies and inspect blocked roles and retry costs.',
        '2026-12-19 · v0.1.0-dev.4 · Write a task on Home, choose an AI and review before sending. Your project remembers the provider.',
        '2026-12-19 · v0.1.0-dev.3 · Antigravity CLI support, reported token counts and background workspace saves.',
        '2026-12-17 · v0.1.0-dev.2 · Offline AI tool icons and build identification with --version.',
        '2026-12-17 · v0.1.0-dev. The Apple Silicon preview includes a native editor, local Git review, terminals and editable AI handoffs.',
        '2026-12-16 · b61889a. Local preview packaging and the offline locked-license inventory were updated. This commit does not publish a release.',
        '2026-12-16 · eb7eeff. Local AI review, external-effect and service ownership paths were expanded. The exact commit records the source changes.',
        '2026-12-16 · e04053f. Download selection began requiring published status, verified installation and launch evidence. The checked-in release list remains empty.'
      ]}
    ]
  },
  ko: {
    download:'다운로드', language:'언어', eyebrow:'문서', title:'Kitweft 사용 안내',
    intro:'Kitweft v0.1.0-dev.6는 Mac, Windows, Linux 한정 프리뷰입니다. Apple 공증이 없는 임시 서명 앱으로 macOS에서 실행이 차단될 수 있습니다.',
    footer:'로컬 중심 개발 미리보기.',
    sections:[
      {title:'시작하기',body:[
        '로컬 폴더를 열거나 개발 빌드를 시작할 때 경로를 전달하세요. Git 저장소와 일반 폴더를 모두 사용할 수 있습니다. Projects에서 선택한 루트를 탐색하고 그룹·태그·보관을 관리하며 이동한 프로젝트 기록을 다시 연결할 수 있습니다.',
        '네이티브 편집기에서 UTF-8 파일을 열고 Cmd/Ctrl+S로 저장하세요. 실행 취소와 다시 실행은 플랫폼 단축키를 사용합니다. 저장하지 않은 초안은 재시작 후 복원되지 않습니다. Remember tabs는 저장된 파일 경로만 기록합니다.',
        '신뢰하는 저장소에서만 Trust & inspect Git을 선택하세요. Git은 설정된 필터를 실행할 수 있습니다. 커밋이나 Push 전에 Diff와 Stage 내용을 검토하세요.'
      ]},
      {title:'프로젝트·Git·서비스',body:[
        'Projects에서 작업 공간과 스택 단서를 확인하고 파일·캐시 용량을 측정할 수 있습니다. 기본 탐색은 숨김 폴더, 링크와 생성 폴더를 제외합니다. 폴더를 이동했다면 Reconnect로 저장된 메모와 그룹을 연결하세요.',
        'Git 작업에는 명시적 검토 단계가 있습니다. Worktree는 병렬 수정을 분리합니다. 통합 테스트는 임시 Worktree를 사용하며 테스트한 브랜치 커밋을 기록합니다.',
        'Services는 검토한 전경 명령을 실행합니다. Worktree 서비스 계획에는 별도 로컬 데이터·캐시·임시 폴더와 루프백 포트가 할당됩니다. 이 폴더는 OS 샌드박스가 아닙니다. Worktree를 제거하기 전에 서비스를 중지해야 합니다.'
      ]},
      {title:'AI 에이전트와 사용량',body:[
        '설치된 Codex, Claude Code, Gemini CLI, OpenCode, Aider 또는 로컬 모델을 지원 어댑터로 연결할 수 있습니다. 사용 가능 여부와 계정 권한은 각 도구에 따라 달라집니다. Kitweft가 계정을 만들거나 사용료를 결제하지는 않습니다.',
        '역할 프로필과 Mission control은 작업, 세션, 로그, 검토 근거를 연결합니다. 에이전트 결과, 테스트 통과, 병합, 배포는 서로 다른 사건으로 기록합니다.',
        'Usage는 제공된 로컬 요청·토큰·비용을 표시합니다. 추천에는 최근 로컬 기록과 기록된 지출 한도를 사용합니다. 제공자 측 실제 한도와 진행 중인 청구액은 알 수 없습니다. 다른 제공자에게 프로젝트 데이터를 보내기 전에 권한을 확인하세요.'
      ]},
      {title:'백업과 복구',body:[
        'Backups에서 프로젝트 그룹, 편집기 경로, 프로젝트 메모를 선택해 로컬에 저장할 수 있습니다. 연속된 같은 선택 백업은 최신 로컬 스냅샷을 재사용합니다. 별도의 공유용 백업은 비공개 프로젝트 메모를 제외합니다.',
        '향후 업데이트 전에는 로컬 데이터 형식을 확인하고 안전 백업을 만드세요. 이 백업은 확장 설정, 사용량 기록, 검색 인덱스, 대화 기록, OS 비밀값을 포함하지 않습니다. 앱 전체를 되돌리는 수단은 아닙니다.',
        '복구할 때는 로컬 스냅샷 ID를 입력하고 설정 파일 하나를 미리 확인하세요. 미리보기 이후 파일이 바뀌면 복원이 거부됩니다. 기존 바이트는 별도 복구 파일에 남기며 다른 설정 파일은 건드리지 않습니다.'
      ]},
      {title:'Kitweft 개발',body:[
        '데스크톱과 코어 크레이트는 Rust 작업 공간을 이룹니다. 고정된 툴체인과 OS별 네이티브 빌드 도구를 준비하세요. 코어에는 cargo test --locked -p kitweft-core, 화면 실행 없는 데스크톱 컴파일에는 cargo check --locked -p kitweft-desktop을 사용합니다.',
        'cargo xtask check는 포맷, 엄격한 Clippy, 헤드리스 테스트와 네이티브 빌드를 실행합니다. 창 동작을 증명하지는 않습니다. cargo xtask package는 로컬 미리보기 압축 파일과 설치기, 체크섬을 만듭니다. 기기 설치와 입력 테스트는 별도 출시 검사입니다.',
        '프리뷰는 직접 다운로드할 수 있습니다. 추가 검증 전까지 자동 업데이트 채널에는 등록하지 않습니다.'
      ]},
      {title:'외부 도구와 플러그인 선언',body:[
        '내장 어댑터는 설치된 프로그램을 찾습니다. 사용자 정의 어댑터에는 이름, 절대 실행 경로, 리터럴 인자가 들어갑니다. 실행 전에 경로와 최종 인자를 확인하세요. 탐색 중에는 저장소 파일을 실행하지 않습니다.',
        '버전이 있는 선언 파일은 schema 1과 name, publisher, version, executable, arguments, unsigned:true를 사용합니다. 가져오기 전에 출처와 변경 사항을 보여줍니다. 실행 경로나 인자가 바뀌면 다시 승인해야 합니다. 내보내기는 자격 증명을 제외한 새 파일을 만듭니다.',
        '확장을 가져오기 전에 게시자와 요청 권한을 확인하세요. 직접 등록한 MCP와 프로젝트 MCP는 실행 파일의 해시를 저장합니다. 변경 승인 전 새 파일을 확인하세요.'
      ]},
      {title:'Rust API 안내',body:[
        '코어 크레이트는 내부 Rust API이며 아직 안정성 보장이 없습니다. extensions::preview_import는 서명되지 않은 선언을 검사합니다. apply_import는 선언과 로컬 등록을 다시 확인한 뒤 저장합니다. export_manifest는 새 선언 파일을 만듭니다.',
        'backups::create_selected는 허용된 파일 일부를 저장하고 기존 로컬 스냅샷 재사용 여부를 반환합니다. updates::eligibility는 알려진 설정 형식을 확인하고 checkpoint는 검토된 로컬 백업을 만듭니다. preview_recovery와 restore_recovery는 설정 파일 하나를 처리합니다.',
        'search_index::update는 크기가 제한된 선택형 해시 후보 인덱스를 만듭니다. query는 현재 파일을 다시 읽어 결과를 확인합니다. supervisor::status_at과 stop_at은 실행 ID와 협조적 요청을 사용합니다. 저장된 PID만으로 다른 프로세스에 종료 신호를 보내지 않습니다.'
      ]},
      {title:'개발 변경 기록',body:[
        '2026-12-19 · v0.1.0-dev.6 · MCP 연결과 PNG 비교를 검색할 수 있습니다. Git 없이도 파일을 편집하고 저장할 수 있습니다.',
        '2026-12-19 · v0.1.0-dev.5 · 프로젝트별 새 창, AI 답변 전체 복사, 중단된 역할과 재시도 비용 확인을 지원합니다.',
        '2026-12-19 · v0.1.0-dev.4 · 홈에서 요청을 적고 AI를 선택한 뒤 전송 전에 확인하세요. 프로젝트별로 선택한 AI를 기억합니다.',
        '2026-12-19 · v0.1.0-dev.3 · Antigravity CLI 연동, 토큰 사용량 표시와 작업 공간 백그라운드 저장을 추가했습니다.',
        '2026-12-17 · v0.1.0-dev.2 · AI 도구 로고를 오프라인에서도 표시하고 --version으로 빌드 버전을 확인할 수 있습니다.',
        '2026-12-17 · v0.1.0-dev. Apple Silicon용 프리뷰에서 편집기, Git 검토, 터미널과 AI 인계 초안을 사용할 수 있습니다.',
        '2026-12-16 · b61889a. 로컬 미리보기 패키징과 오프라인 잠금 파일 라이선스 점검을 갱신했습니다. 공개 릴리스는 게시하지 않았습니다.',
        '2026-12-16 · eb7eeff. 로컬 AI 검토, 외부 효과, 서비스 소유권 처리 경로를 확장했습니다. 정확한 변경은 해당 커밋에 기록되어 있습니다.',
        '2026-12-16 · e04053f. 다운로드 선택에 게시 상태와 설치·실행 검증 근거를 요구하도록 변경했습니다. 저장소의 공개 릴리스 목록은 비어 있습니다.'
      ]}
    ]
  },
  ja: {
    download:'ダウンロード', language:'言語', eyebrow:'ドキュメント', title:'Kitweft ガイド',
    intro:'Kitweft v0.1.0-dev.6 は Mac、Windows、Linux 向けの限定プレビューです。アドホック署名のみで Apple 公証がなく、macOS が起動を制限する場合があります。',
    footer:'ローカル中心の開発プレビュー。',
    sections:[
      {title:'はじめに',body:[
        'ローカルフォルダーを開くか、開発ビルドの起動時にパスを指定します。Git リポジトリと通常のフォルダーに対応します。Projects では選択したルートを調べ、グループ・タグ・保管を管理し、移動したプロジェクトの記録を再接続できます。',
        'ネイティブエディターで UTF-8 ファイルを開き、Cmd/Ctrl+S で保存します。取り消しとやり直しは各 OS のショートカットを使います。未保存の下書きは再起動後に復元されません。Remember tabs は保存済みファイルのパスだけを記録します。',
        '信頼できるリポジトリでのみ Trust & inspect Git を選びます。Git は設定済みフィルターを実行する場合があります。コミットや Push の前に差分とステージ内容を確認してください。'
      ]},
      {title:'プロジェクト・Git・サービス',body:[
        'Projects では作業スペースや使用技術の手掛かりを確認し、ファイルとキャッシュの容量を測定できます。既定の探索では隠しフォルダー、リンク、生成フォルダーを除外します。フォルダーを移動した場合は Reconnect で保存済みメモとグループを結び直します。',
        'Git 操作には明示的な確認段階があります。Worktree は並行編集を分離します。統合テストは一時 Worktree を使用し、テスト対象のブランチコミットを記録します。',
        'Services は確認済みのフォアグラウンドコマンドを起動します。Worktree ごとにローカルのデータ・キャッシュ・一時フォルダーとループバックポートを割り当てます。これらのフォルダーは OS のサンドボックスではありません。Worktree の削除前にサービスを停止してください。'
      ]},
      {title:'AI エージェントと使用量',body:[
        'インストール済みの Codex、Claude Code、Gemini CLI、OpenCode、Aider、またはローカルモデルを対応アダプターで接続できます。利用可否とアカウント権限は各ツールに依存します。Kitweft はアカウント作成や支払いを行いません。',
        '役割プロフィールと Mission control はタスク、セッション、ログ、確認の根拠を結びます。エージェントの結果、テスト成功、マージ、デプロイは別々の事象です。',
        'Usage は提供されたローカルの要求数、トークン数、費用を表示します。提案には最近のローカル記録と記録済み支出上限を使います。提供元の実際の上限や処理中の請求額は不明です。他の提供元にプロジェクトデータを送る前に権限を確認してください。'
      ]},
      {title:'バックアップと復元',body:[
        'Backups ではプロジェクトのグループ、エディターのパス、プロジェクトメモを選んでローカルに保存できます。連続する同一の選択バックアップは最新のローカルスナップショットを再利用します。共有用バックアップは非公開のプロジェクトメモを除外します。',
        '将来の更新前にはローカルデータ形式を確認して安全なチェックポイントを作成します。拡張設定、使用量記録、検索インデックス、会話記録、OS の秘密情報は含まれません。アプリ全体のロールバックではありません。',
        '復元時はローカルスナップショット ID を入力し、設定ファイルを一つずつ確認します。確認後にファイルが変わった場合は復元を拒否します。現在のバイト列は別の復元ファイルに残し、他の設定ファイルには触れません。'
      ]},
      {title:'Kitweft の開発',body:[
        'デスクトップとコアのクレートは Rust ワークスペースです。固定されたツールチェーンと OS 固有のビルドツールを用意します。コアには cargo test --locked -p kitweft-core、画面を開かないデスクトップのコンパイルには cargo check --locked -p kitweft-desktop を使います。',
        'cargo xtask check はフォーマット、厳格な Clippy、ヘッドレステスト、ネイティブビルドを実行します。ウィンドウの動作までは証明しません。cargo xtask package はローカルプレビューのアーカイブ、インストーラー、チェックサムを作ります。端末へのインストールと入力テストは別のリリース確認です。',
        'プレビューは手動ダウンロードです。追加検証が完了するまで自動更新チャンネルには掲載しません。'
      ]},
      {title:'外部ツールとプラグイン宣言',body:[
        '組み込みアダプターはインストール済みプログラムを検出します。カスタムアダプターには名前、絶対パスの実行ファイル、リテラル引数が含まれます。起動前に実行ファイルと展開後の引数を確認します。探索中にリポジトリのファイルは実行しません。',
        'バージョン付き宣言は schema 1 と name、publisher、version、executable、arguments、unsigned:true を使います。インポート前に出所と変更を表示します。実行ファイルや引数が変われば再承認が必要です。エクスポートでは認証情報を含まない新規ファイルを作ります。',
        'インポート前に発行元と権限を確認してください。手動登録とプロジェクトの MCP は実行ファイルのハッシュを保存します。変更を承認する前に新しいファイルを確認してください。'
      ]},
      {title:'Rust API リファレンス',body:[
        'コアクレートは内部 Rust API で、まだ安定性を保証しません。extensions::preview_import は未署名の宣言を検査します。apply_import は宣言とローカル登録を再確認して保存します。export_manifest は新しい宣言ファイルを作ります。',
        'backups::create_selected は許可されたファイルの一部を保存し、既存スナップショットの再利用を報告します。updates::eligibility は既知の設定形式を確認し、checkpoint は確認済みのローカルバックアップを作ります。preview_recovery と restore_recovery は設定ファイルを一つずつ処理します。',
        'search_index::update は上限付きの任意のハッシュ候補インデックスを作ります。query は現在のファイルで結果を再確認します。supervisor::status_at と stop_at は実行 ID と協調的な要求を使います。保存された PID だけを根拠に他のプロセスへ停止シグナルを送りません。'
      ]},
      {title:'開発変更履歴',body:[
        '2026-12-19 · v0.1.0-dev.6 · MCP 登録と PNG 比較を検索できます。Git がなくても編集と保存が可能です。',
        '2026-12-19 · v0.1.0-dev.5 · 別ウィンドウでのプロジェクト表示、AI 回答の全文コピー、停止した役割と再試行費用の確認に対応しました。',
        '2026-12-19 · v0.1.0-dev.4 · ホームで依頼を入力し、AI を選んで送信前に確認できます。プロジェクトごとに選択を保存します。',
        '2026-12-19 · v0.1.0-dev.3 · Antigravity CLI 連携、トークン使用量表示、ワークスペースのバックグラウンド保存に対応しました。',
        '2026-12-17 · v0.1.0-dev.2 · オフラインでの AI ツールのロゴ表示と --version によるバージョン確認に対応しました。',
        '2026-12-17 · v0.1.0-dev。Apple Silicon プレビューにはエディター、Git レビュー、ターミナルと AI 引き継ぎ下書きが含まれます。',
        '2026-12-16 · b61889a。ローカルプレビューのパッケージ化とオフラインのロック済みライセンス一覧を更新しました。このコミットはリリースを公開しません。',
        '2026-12-16 · eb7eeff。ローカル AI 確認、外部効果、サービスの所有権処理を拡張しました。正確な変更は当該コミットに記録されています。',
        '2026-12-16 · e04053f。ダウンロード選択に公開状態とインストール・起動の検証証拠を要求するよう変更しました。公開リリース一覧は空のままです。'
      ]}
    ]
  },
  zh: {
    download:'下载', language:'语言', eyebrow:'文档', title:'Kitweft 使用指南',
    intro:'Kitweft v0.1.0-dev.6 提供 Mac、Windows 和 Linux 预览版，仅在 Apple Silicon Mac 上完成真机验证。此预览版仅使用临时签名，未经 Apple 公证，macOS 可能阻止启动。',
    footer:'以本地为中心的开发预览版。',
    sections:[
      {title:'开始使用',body:[
        '打开本地文件夹，或在启动开发版本时传入路径。Kitweft 支持 Git 仓库和普通文件夹。在 Projects 中可以扫描所选目录，管理分组、标签和归档，并重新关联已移动项目的记录。',
        '在原生编辑器中打开 UTF-8 文件，按 Cmd/Ctrl+S 保存。撤销和重做使用平台快捷键。未保存的草稿不会在重启后恢复。Remember tabs 只记录已保存文件的路径。',
        '仅在信任仓库时选择 Trust & inspect Git。Git 可能运行已配置的过滤器。提交或推送前，请检查差异和暂存内容。'
      ]},
      {title:'项目、Git 与服务',body:[
        'Projects 可查看工作区、技术栈线索，并测量文件和缓存大小。默认扫描会排除隐藏目录、链接和生成目录。移动文件夹后，可用 Reconnect 关联已保存的笔记和分组。',
        'Git 操作有明确的检查步骤。Worktree 隔离并行编辑。集成测试使用临时 Worktree，并记录接受测试的分支提交。',
        'Services 可启动已检查的前台命令。每个 Worktree 服务计划有独立的本地数据、缓存和临时目录及回环端口。这些目录不是操作系统沙箱。移除 Worktree 前必须先停止服务。'
      ]},
      {title:'AI 代理与用量',body:[
        '可通过相应适配器连接已安装的 Codex、Claude Code、Gemini CLI、OpenCode、Aider 或本地模型。可用性和账户授权取决于各工具。Kitweft 不会创建账户或支付费用。',
        '角色配置和 Mission control 关联任务、会话、日志与检查证据。代理结果、测试通过、合并和部署是不同事件。',
        'Usage 显示提供到本机的请求、令牌和费用数据。推荐只使用近期本地记录和已记录的支出上限。服务提供方的实时额度和处理中费用仍未知。向其他提供方发送项目数据前，请确认权限。'
      ]},
      {title:'备份与恢复',body:[
        'Backups 可选择在本地保存项目分组、编辑器路径和项目笔记。连续创建内容相同的所选备份时会复用最新本地快照。单独的共享备份排除私人项目笔记。',
        '未来更新前，请检查本地数据格式并创建安全检查点。该备份不含扩展设置、用量记录、搜索索引、会话记录和操作系统密钥。它不能回滚整个应用。',
        '恢复时输入本地快照 ID，逐个预览设置文件。若预览后文件发生变化，恢复会被拒绝。原有字节保存在单独的恢复文件中，其他设置文件保持不变。'
      ]},
      {title:'开发 Kitweft',body:[
        '桌面和核心 crate 组成 Rust 工作区。请安装固定工具链和操作系统所需的原生构建工具。使用 cargo test --locked -p kitweft-core 测试核心逻辑，使用 cargo check --locked -p kitweft-desktop 在不打开窗口的情况下检查桌面编译。',
        'cargo xtask check 执行格式、严格 Clippy、无界面测试和原生构建，但不能证明窗口行为。cargo xtask package 生成本地预览归档、安装程序及校验值。设备安装和输入测试属于单独的发布检查。',
        '预览版可通过 GitHub 手动下载。在更广泛的设备验证完成之前，自动更新渠道将保持为空。'
      ]},
      {title:'外部工具与插件声明',body:[
        '内置适配器发现已安装的程序。自定义适配器包含名称、可执行文件绝对路径和原样参数。启动前预览可执行文件及解析后的参数。发现过程中不会执行仓库文件。',
        '带版本的声明使用 schema 1，以及 name、publisher、version、executable、arguments 和 unsigned:true。导入前显示来源和变更。可执行文件或参数变化时必须重新批准。导出会创建不含凭据的新文件。',
        '导入前请检查发布者和请求的权限。手动和项目 MCP 注册会保存可执行文件的哈希。批准更改前请验证新文件。'
      ]},
      {title:'Rust API 参考',body:[
        '核心 crate 属于内部 Rust API，目前不保证稳定性。extensions::preview_import 检查未签名声明。apply_import 重新检查声明与本地注册后保存。export_manifest 创建新的声明文件。',
        'backups::create_selected 保存允许的文件子集并报告是否复用本地快照。updates::eligibility 检查已知本地设置格式，checkpoint 创建已审核的本地备份。preview_recovery 和 restore_recovery 每次处理一个设置文件。',
        'search_index::update 创建有数量限制的可选哈希候选索引。query 对照当前文件验证结果。supervisor::status_at 和 stop_at 使用运行 ID 与协作式请求，不会仅凭保存的 PID 向其他进程发送终止信号。'
      ]},
      {title:'开发更新记录',body:[
        '2026-12-19 · v0.1.0-dev.6 · 支持搜索 MCP 注册和 PNG 比较。没有 Git 也能编辑和保存文件。',
        '2026-12-19 · v0.1.0-dev.5 · 支持在新窗口打开项目、复制完整 AI 回复、查看阻塞任务和重试费用。',
        '2026-12-19 · v0.1.0-dev.4 · 在主页输入任务，选择 AI 并在发送前确认。每个项目会记住所选的 AI。',
        '2026-12-19 · v0.1.0-dev.3 · 新增 Antigravity CLI 集成、令牌用量显示和工作区后台保存。',
        '2026-12-17 · v0.1.0-dev.2 · 新增离线 AI 工具图标，可用 --version 查看版本。',
        '2026-12-17 · v0.1.0-dev。Apple Silicon 预览版包含本地编辑器、Git 审查、终端和可编辑的 AI 交接草稿。',
        '2026-12-16 · b61889a。更新本地预览打包与离线锁定依赖许可证清单。此提交未发布公开版本。',
        '2026-12-16 · eb7eeff。扩展本地 AI 检查、外部效果与服务所有权处理。准确变更记录在对应提交中。',
        '2026-12-16 · e04053f。下载选择开始要求已发布状态以及安装和启动验证证据。仓库中的公开发布列表仍为空。'
      ]}
    ]
  }
};
function guideLanguage(code) {
  const value = String(code || '').toLowerCase();
  if (/^zh[-_](?:tw|hk|mo|hant)/.test(value)) return 'en';
  const primary = value.split(/[-_]/)[0];
  return Object.hasOwn(GUIDE, primary) ? primary : 'en';
}
function selectedLanguage(query, stored, browser) {
  const requested = new URLSearchParams(query || '').get('lang');
  return guideLanguage(requested || stored || browser);
}
function renderGuide(document, lang) {
  const copy = GUIDE[lang] || GUIDE.en;
  document.getElementById('download-link').href = `./?lang=${encodeURIComponent(lang)}`;
  document.documentElement.lang = lang === 'zh' ? 'zh-Hans' : lang;
  document.title = `Kitweft — ${copy.eyebrow}`;
  for (const [id, value] of Object.entries({ 'download-link':copy.download, 'language-label':copy.language, eyebrow:copy.eyebrow, title:copy.title, intro:copy.intro, footer:copy.footer })) document.getElementById(id).textContent = value;
  const nav = document.getElementById('topics');
  const sections = document.getElementById('sections');
  nav.replaceChildren(); sections.replaceChildren();
  copy.sections.forEach((item, index) => {
    const id = SECTIONS[index];
    const link = document.createElement('a'); link.href = `#${id}`; link.textContent = item.title; nav.append(link);
    const section = document.createElement('section'); section.id = id; section.className = 'docs-section';
    const heading = document.createElement('h2'); heading.textContent = item.title; section.append(heading);
    item.body.forEach(paragraph => { const p = document.createElement('p'); p.textContent = paragraph; section.append(p); });
    sections.append(section);
  });
  document.getElementById('language').value = lang;
}
function startGuide() {
  let stored = null;
  try { stored = window.localStorage.getItem('kitweft-language'); } catch {}
  const lang = selectedLanguage(window.location.search, stored, navigator.language);
  renderGuide(document, lang);
  document.getElementById('language').addEventListener('change', event => {
    const selected = guideLanguage(event.target.value);
    try { window.localStorage.setItem('kitweft-language', selected); } catch {}
    const url = new URL(window.location.href); url.searchParams.set('lang', selected);
    window.location.href = url.toString();
  });
}
if (typeof window !== 'undefined') window.addEventListener('DOMContentLoaded', startGuide);
if (typeof module !== 'undefined') module.exports = {GUIDE,SECTIONS,guideLanguage,selectedLanguage,renderGuide};
