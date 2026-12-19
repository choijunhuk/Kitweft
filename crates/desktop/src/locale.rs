//! Localized interface copy. Unknown keys retain their English text.
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU8, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

const UNINITIALIZED: u8 = u8::MAX;
static LANGUAGE: AtomicU8 = AtomicU8::new(UNINITIALIZED);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Language {
    English = 0,
    Korean = 1,
    Japanese = 2,
    Chinese = 3,
}

impl Language {
    fn from_code(code: &str) -> Option<Self> {
        let code = code.trim();
        let primary = code.split(['-', '_', '.', ':']).next()?;
        match primary.to_ascii_lowercase().as_str() {
            "en" => Some(Self::English),
            "ko" => Some(Self::Korean),
            "ja" => Some(Self::Japanese),
            "zh" if code.split(['-', '_', '.', ':']).skip(1).any(|part| {
                matches!(
                    part.to_ascii_lowercase().as_str(),
                    "hant" | "tw" | "hk" | "mo"
                )
            }) =>
            {
                None
            }
            "zh" => Some(Self::Chinese),
            _ => None,
        }
    }

    fn code(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::Korean => "ko",
            Self::Japanese => "ja",
            Self::Chinese => "zh",
        }
    }

    fn next(self) -> Self {
        match self {
            Self::English => Self::Korean,
            Self::Korean => Self::Japanese,
            Self::Japanese => Self::Chinese,
            Self::Chinese => Self::English,
        }
    }
}

fn setting_path() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(|home| PathBuf::from(home).join(".kitweft/language"))
}

fn read_choice(path: &Path) -> Option<Language> {
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > 16 {
        return None;
    }
    let value = fs::read_to_string(path).ok()?;
    Language::from_code(value.trim().trim_start_matches('\u{feff}'))
}

fn detect_system() -> Language {
    #[cfg(target_os = "macos")]
    {
        // Finder launches do not reliably inherit the user's shell locale.
        if let Ok(output) = std::process::Command::new("/usr/bin/defaults")
            .args(["read", "-g", "AppleLanguages"])
            .output()
            && output.status.success()
            && let Some(language) = apple_languages(&String::from_utf8_lossy(&output.stdout))
        {
            return language;
        }
        if let Ok(output) = std::process::Command::new("/usr/bin/defaults")
            .args(["read", "-g", "AppleLocale"])
            .output()
            && output.status.success()
            && let Some(language) = Language::from_code(&String::from_utf8_lossy(&output.stdout))
        {
            return language;
        }
    }
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetUserDefaultLocaleName(locale: *mut u16, length: i32) -> i32;
        }
        let mut buffer = [0u16; 85];
        // SAFETY: Windows writes at most `length` UTF-16 code units into this buffer.
        let length = unsafe { GetUserDefaultLocaleName(buffer.as_mut_ptr(), buffer.len() as i32) };
        if length > 1
            && length as usize <= buffer.len()
            && let Some(language) =
                Language::from_code(&String::from_utf16_lossy(&buffer[..length as usize - 1]))
        {
            return language;
        }
    }
    from_environment(|name| std::env::var(name).ok())
}

#[cfg(target_os = "macos")]
fn apple_languages(output: &str) -> Option<Language> {
    output.lines().find_map(|line| {
        let entry = line.trim().trim_matches(['(', ')', ',', '"', ' ']);
        Language::from_code(entry)
    })
}

fn from_environment(get: impl Fn(&str) -> Option<String>) -> Language {
    let base = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(&get)
        .find(|value| !value.is_empty());
    if base.is_none() {
        return Language::English;
    }
    if base
        .as_deref()
        .is_some_and(|value| matches!(value, "C" | "POSIX") || value.starts_with("C."))
    {
        return Language::English;
    }
    if let Some(priority) = get("LANGUAGE")
        && let Some(language) = priority.split(':').find_map(Language::from_code)
    {
        return language;
    }
    base.as_deref()
        .and_then(Language::from_code)
        .unwrap_or(Language::English)
}

fn current() -> Language {
    let code = LANGUAGE.load(Ordering::Acquire);
    if code != UNINITIALIZED {
        return match code {
            1 => Language::Korean,
            2 => Language::Japanese,
            3 => Language::Chinese,
            _ => Language::English,
        };
    }
    let selected = setting_path()
        .as_deref()
        .and_then(read_choice)
        .unwrap_or_else(detect_system);
    LANGUAGE.store(selected as u8, Ordering::Release);
    selected
}

fn write_choice(path: &Path, choice: Language) -> io::Result<()> {
    if path
        .symlink_metadata()
        .is_ok_and(|meta| meta.file_type().is_symlink())
    {
        return Err(io::Error::other("Language preference is a symbolic link"));
    }
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("Invalid language path"))?;
    fs::create_dir_all(parent)?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_nanos();
    let temporary = parent.join(format!(".language-{}-{stamp}.tmp", std::process::id()));
    let result = (|| {
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary)?;
        file.write_all(choice.code().as_bytes())?;
        file.sync_all()?;
        fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

pub fn cycle() -> io::Result<()> {
    let next = current().next();
    let path =
        setting_path().ok_or_else(|| io::Error::other("User settings folder unavailable"))?;
    write_choice(&path, next)?;
    LANGUAGE.store(next as u8, Ordering::Release);
    Ok(())
}

pub fn label() -> &'static str {
    match current() {
        Language::English => "English",
        Language::Korean => "한국어",
        Language::Japanese => "日本語",
        Language::Chinese => "简体中文",
    }
}

pub fn tr(english: &'static str) -> &'static str {
    localized(english, current())
}

fn localized(english: &'static str, language: Language) -> &'static str {
    if language == Language::English {
        return english;
    }
    let values = match english {
        "Connect MCP servers or compare PNGs" => [
            "MCP 서버 연결과 PNG 비교",
            "MCP サーバー接続と PNG 比較",
            "连接 MCP 服务器或比较 PNG",
        ],
        "Check tokens, costs and budget limits" => [
            "토큰 사용량, 비용 및 예산 한도 확인",
            "トークン使用量・料金・予算上限を確認",
            "查看令牌、费用和预算上限",
        ],
        "Choose an AI and review a message" => [
            "AI 선택 및 대화 전송 검토",
            "AI を選んで送信内容を確認",
            "选择 AI 并检查消息",
        ],
        "Assign roles and review blocked tasks" => [
            "역할 배정 및 차단된 작업 확인",
            "役割の割り当てと停止したタスクの確認",
            "分配角色并查看阻塞任务",
        ],
        "Resume work and reopen saved conversations" => [
            "작업 복귀 및 저장한 대화 다시 열기",
            "作業再開と保存済み会話の復元",
            "恢复工作并打开已保存的会话",
        ],
        "Manage project access and data sharing" => [
            "프로젝트 접근 권한 및 외부 전송 관리",
            "プロジェクトのアクセス権限と外部送信を管理",
            "管理项目权限和数据共享",
        ],
        "Find running services and ports" => [
            "실행 중인 서비스와 포트 찾기",
            "実行中のサービスとポートを検索",
            "查找运行中的服务和端口",
        ],
        "Save or restore settings and history" => [
            "설정 및 기록 백업과 복원",
            "設定と履歴のバックアップと復元",
            "备份或恢复设置和历史记录",
        ],
        "Review pull requests, issues and CI" => [
            "PR과 이슈 및 CI 확인",
            "プルリクエスト、課題、CI を確認",
            "查看拉取请求、议题和 CI",
        ],
        "Find favorites or create a project" => [
            "즐겨찾기 검색과 새 프로젝트 만들기",
            "お気に入りの検索とプロジェクト作成",
            "查找收藏或创建项目",
        ],
        "Review changes and stage files" => [
            "변경 사항 검토 및 파일 스테이징",
            "変更を確認してファイルをステージ",
            "检查更改并暂存文件",
        ],
        "Explorer left" => ["왼쪽 탐색기", "左のエクスプローラー", "左侧文件栏"],
        "Explorer right" => ["오른쪽 탐색기", "右のエクスプローラー", "右侧文件栏"],
        "Compact" => ["좁은 탐색기", "コンパクト", "紧凑模式"],
        "Focus mode" => ["집중 모드", "集中モード", "专注模式"],
        "IDE bridge" => ["IDE 연결", "IDE 連携", "IDE 连接"],
        "Release downloads" => ["릴리스 다운로드", "リリースのダウンロード", "下载发布文件"],
        "Service chains" => ["서비스 시작 순서", "サービス起動順", "服务启动顺序"],
        "Compare from here" => ["비교 기준 선택", "比較元に設定", "选为比较基准"],
        "Clear comparison" => ["비교 해제", "比較を解除", "清除比较"],
        "Compare edits" => ["변경 비교", "変更を比較", "比较更改"],
        "Prepare integration order" => ["통합 순서 준비", "統合順序を準備", "准备集成顺序"],
        "Review task commit" => ["작업 커밋 검토", "タスクのコミットを確認", "检查任务提交"],
        "Confirm local link" => ["로컬 연결 확정", "ローカル関連付けを確定", "确认本地关联"],
        "Review removal by name" => [
            "이름으로 로그인 시작 해제 검토",
            "名前でログイン項目の解除を確認",
            "按名称检查登录项移除",
        ],
        "Review login startup" => [
            "로그인 시 시작 검토",
            "ログイン時の起動を確認",
            "检查登录启动",
        ],
        "Enable at login" => ["로그인 시 시작 등록", "ログイン時に起動", "登录时启动"],
        "Remove login entry" => [
            "로그인 시작 해제",
            "ログイン時の起動を解除",
            "移除登录启动项",
        ],
        "Checking login settings…" => [
            "로그인 설정 확인 중…",
            "ログイン設定を確認中…",
            "正在检查登录设置…",
        ],
        "Trust only known projects. The command runs at login, even if project scripts change." => {
            [
                "신뢰하는 프로젝트만 등록하세요. 프로젝트 스크립트가 바뀌어도 로그인 시 명령이 실행됩니다.",
                "信頼できるプロジェクトのみ登録してください。スクリプト変更後もログイン時に実行されます。",
                "仅注册可信项目。即使项目脚本发生更改，登录时也会执行命令。",
            ]
        }
        "Login entry removed. Running services are unchanged." => [
            "로그인 시작을 해제했습니다. 실행 중인 서비스는 유지됩니다.",
            "ログイン時の起動を解除しました。実行中のサービスは維持されます。",
            "已移除登录启动项。正在运行的服务不受影响。",
        ],
        "Login entry saved. No service started now." => [
            "로그인 시작을 등록했습니다. 지금은 실행하지 않았습니다.",
            "ログイン時の起動を登録しました。今は起動していません。",
            "已保存登录启动项。现在未启动服务。",
        ],
        "Check the login entry before confirming." => [
            "확정 전에 로그인 시작 항목을 확인하세요.",
            "確定前にログイン項目を確認してください。",
            "请在确认前检查登录启动项。",
        ],
        "Review pending edit" => ["미확인 편집 검토", "未確認の編集を確認", "检查待确认的编辑"],
        "Confirm task stopped" => ["작업 종료 확인", "タスク停止を確認", "确认任务已停止"],
        "Assign to Codex role" => [
            "Codex 역할에 할당",
            "Codex 担当者に割り当て",
            "分配给 Codex 角色",
        ],
        "Return to read-only" => ["읽기 전용으로 복귀", "読み取り専用に戻す", "恢复只读"],
        "Only live terminals in this window can be selected. Exited shells cannot be reattached." => {
            [
                "이 창에서 실행 중인 터미널만 선택할 수 있습니다. 종료된 셸은 다시 연결할 수 없습니다.",
                "このウィンドウで実行中の端末のみ選択できます。終了したシェルには再接続できません。",
                "只能选择此窗口中正在运行的终端。已退出的 Shell 无法重新连接。",
            ]
        }
        "Review background services" => [
            "백그라운드 서비스 확인",
            "バックグラウンドサービスを確認",
            "检查后台服务",
        ],
        "Review background service" => ["서비스 검토", "サービスを確認", "查看服务"],
        "Saved session changed. Reload the summary." => [
            "저장된 세션이 변경됐습니다. 요약을 다시 불러오세요.",
            "保存したセッションが変更されました。概要を再読み込みしてください。",
            "已保存的会话已更改。请刷新摘要。",
        ],
        "Background services at last check" => [
            "마지막 확인 시점의 백그라운드 서비스",
            "前回確認時のバックグラウンドサービス",
            "上次检查的后台服务",
        ],
        "Checking background services…" => [
            "백그라운드 서비스 확인 중…",
            "バックグラウンドサービスを確認中…",
            "正在检查后台服务…",
        ],
        "No background runs found." => [
            "백그라운드 실행 기록이 없습니다.",
            "バックグラウンド実行の記録がありません。",
            "未发现后台运行记录。",
        ],
        "Unreadable service profiles" => [
            "읽을 수 없는 서비스 프로필",
            "読み取れないサービスプロファイル",
            "无法读取的服务配置",
        ],
        "Multiple matching profiles · choose in Service profiles" => [
            "동일 명령 프로필 여러 개 · 서비스 프로필에서 선택",
            "複数の候補あり · サービスプロファイルで選択",
            "多个匹配项 · 请在服务配置中选择",
        ],
        "Unreadable records" => ["읽을 수 없는 기록", "読み取れない記録", "无法读取的记录"],
        "Previous run · lock released" => [
            "이전 실행 · 잠금 해제됨",
            "以前の実行 · ロック解除済み",
            "之前的运行 · 锁已释放",
        ],
        "No recent supervisor response" => [
            "최근 관리 프로세스 응답 없음",
            "監視プロセスの応答なし",
            "管理进程最近未响应",
        ],
        "Supervisor responding · readiness unknown" => [
            "관리 프로세스 응답 · 서비스 준비 여부 미확인",
            "監視プロセス応答あり · 準備状況は未確認",
            "管理进程已响应 · 就绪状态未知",
        ],
        "No matching service profile" => [
            "일치하는 서비스 프로필 없음",
            "一致するサービスプロファイルなし",
            "没有匹配的服务配置",
        ],
        "Session history unavailable" => [
            "세션 이력을 불러올 수 없습니다",
            "セッション履歴を読み込めません",
            "无法读取会话历史",
        ],
        "Recent workspace saves · counts only" => [
            "최근 작업 공간 저장 이력 · 개수만 표시",
            "最近のワークスペース保存履歴 · 件数のみ",
            "最近的工作区保存记录 · 仅显示数量",
        ],
        "Review step" => ["단계 검토", "ステップを確認", "查看步骤"],
        "Back to workflow" => ["워크플로우로 돌아가기", "ワークフローに戻る", "返回工作流"],
        "Awaiting approval" => ["승인 대기", "承認待ち", "等待批准"],
        "Service log is no longer available" => [
            "서비스 로그를 더 이상 열 수 없습니다",
            "サービスログを開けません",
            "服务日志已不可用",
        ],
        "Running without output for 15 seconds. Pause to inspect the current location." => [
            "15초 이상 출력 없이 실행 중입니다. 일시 정지하면 현재 위치를 확인할 수 있습니다.",
            "15秒以上出力がありません。一時停止して現在位置を確認できます。",
            "程序已运行至少 15 秒且无输出。可暂停以检查当前位置。",
        ],
        "Delayed debugger request" => {
            ["디버거 응답 지연", "デバッガーの応答遅延", "调试器响应延迟"]
        }
        "Wait or choose Stop. The command will not be repeated." => [
            "기다리거나 중지를 선택하세요. 명령을 자동으로 재실행하지 않습니다.",
            "待機するか停止を選んでください。コマンドは自動再実行されません。",
            "请等待或选择停止。命令不会自动重试。",
        ],
        "Finish or cancel the review in Extensions before leaving." => [
            "확장 기능에서 진행 중인 검토를 완료하거나 취소한 후 이동하세요.",
            "移動する前に拡張機能の確認を完了するかキャンセルしてください。",
            "离开前请完成或取消扩展中的审核。",
        ],
        "Cancel import review" => [
            "가져오기 검토 취소",
            "取り込みの確認をキャンセル",
            "取消导入检查",
        ],
        "Finish or cancel the current import review first." => [
            "먼저 진행 중인 가져오기 검토를 완료하거나 취소하세요.",
            "現在の取り込みを完了するかキャンセルしてください。",
            "请先完成或取消当前的导入检查。",
        ],
        "Draft alternative" => [
            "내 변경을 반영한 결과",
            "自分の変更を反映した結果",
            "采用我的更改后的结果",
        ],
        "Peer alternative" => [
            "상대 변경을 반영한 결과",
            "相手の変更を反映した結果",
            "采用对方更改后的结果",
        ],
        "Open work" => ["열린 작업", "作業中", "已打开的工作"],
        "Find open work" => ["찾기", "検索", "查找"],
        "Workspace return" => ["작업 복귀", "作業の再開", "恢复工作区"],
        "Commands" => ["명령 검색", "コマンド検索", "命令搜索"],
        "Service profiles" => ["서비스 프로필", "サービス設定", "服务配置"],
        "Permissions" => ["권한", "権限", "权限"],
        "Harness tools" => ["하네스 도구", "ハーネスツール", "工具清单"],
        "No matching tools" => ["일치하는 도구 없음", "一致するツールなし", "没有匹配的工具"],
        "Updates" => ["업데이트", "アップデート", "更新"],
        "AI handoffs" => ["AI 인계", "AI 引き継ぎ", "AI 交接"],
        "Debug" => ["디버그", "デバッグ", "调试"],
        "Shared files" => ["공유 파일", "共有ファイル", "共享文件"],
        "Remote SSH terminal" => ["원격 SSH 터미널", "リモート SSH 端末", "远程 SSH 终端"],
        "Remote SSH terminals" => ["원격 SSH 터미널", "リモート SSH 端末", "远程 SSH 终端"],
        "Disconnect SSH" => ["SSH 연결 종료", "SSH を切断", "断开 SSH"],
        "Uses an existing trusted OpenSSH host. No password prompt, forwarding or automatic reconnect. Typed commands run remotely." => {
            [
                "이미 신뢰한 OpenSSH 호스트에 연결합니다. 비밀번호 입력, 포워딩, 자동 재연결은 지원하지 않습니다. 입력한 명령은 원격에서 실행됩니다.",
                "信頼済みの OpenSSH ホストを使います。パスワード入力、転送、自動再接続はありません。入力したコマンドはリモートで実行されます。",
                "使用已信任的 OpenSSH 主机。不提供密码提示、转发或自动重连。输入的命令将在远程执行。",
            ]
        }
        "User and host" => ["사용자와 호스트", "ユーザーとホスト", "用户和主机"],
        "SSH port" => ["SSH 포트", "SSH ポート", "SSH 端口"],
        "Absolute remote POSIX path" => [
            "원격 절대 POSIX 경로",
            "リモートの絶対 POSIX パス",
            "远程绝对 POSIX 路径",
        ],
        "Review SSH target" => ["SSH 대상 검토", "SSH 接続先を確認", "审查 SSH 目标"],
        "Connect reviewed SSH target" => [
            "검토한 SSH 대상에 연결",
            "確認した SSH 接続先に接続",
            "连接已审查的 SSH 目标",
        ],
        "Finish typing before reviewing SSH" => [
            "입력을 확정한 뒤 SSH 대상을 검토하세요",
            "入力を確定してから SSH 接続先を確認してください",
            "请完成输入后再审查 SSH 目标",
        ],
        "Confirm the SSH target before connecting" => [
            "연결 전에 SSH 대상을 확인하세요",
            "接続前に SSH 接続先を確認してください",
            "连接前请确认 SSH 目标",
        ],
        "SSH target changed. Review again" => [
            "SSH 대상이 바뀌었습니다. 다시 검토하세요",
            "SSH 接続先が変更されました。再確認してください",
            "SSH 目标已更改，请重新审查",
        ],
        "SSH connection requested" => [
            "SSH 연결을 요청했습니다",
            "SSH 接続を要求しました",
            "已请求 SSH 连接",
        ],
        "Shared workspace publishing" => [
            "공유 작업 공간 게시",
            "共有ワークスペースへの公開",
            "发布到共享工作区",
        ],
        "Join live viewer" => ["실시간 보기", "ライブ表示に参加", "加入实时查看"],
        "Join live editor" => ["실시간 편집", "ライブ編集に参加", "加入实时编辑"],
        "Pause live sync" => ["실시간 동기화 중지", "同期を一時停止", "暂停实时同步"],
        "Live editing starts from the shared copy and publishes edits automatically. Only join trusted folders." => {
            [
                "실시간 편집은 공유본에서 시작하며 입력이 자동으로 게시됩니다. 신뢰하는 폴더에서만 참여하세요.",
                "共有版を編集すると変更が自動で公開されます。信頼できるフォルダーでのみ参加してください。",
                "实时编辑从共享副本开始，并自动发布修改。请仅加入可信文件夹。",
            ]
        }
        "Live editor · text changes publish automatically to the shared folder" => [
            "실시간 편집 · 입력 내용이 공유 폴더에 자동 게시됩니다",
            "ライブ編集 · 変更は共有フォルダーへ自動公開されます",
            "实时编辑 · 更改会自动发布到共享文件夹",
        ],
        "Live viewer · shared text refreshes automatically" => [
            "실시간 보기 · 공유 내용이 자동으로 새로고침됩니다",
            "ライブ表示 · 共有内容は自動更新されます",
            "实时查看 · 共享内容自动刷新",
        ],
        "Connection paused" => ["연결 일시정지", "接続を一時停止", "连接已暂停"],
        "Connected" => ["연결됨", "接続中", "已连接"],
        "Conflict · choose the shared version or keep your draft" => [
            "충돌 · 공유 버전을 사용하거나 초안을 유지하세요",
            "競合 · 共有版を使うか下書きを保持してください",
            "冲突 · 选择共享版本或保留草稿",
        ],
        "Use shared version" => ["공유 버전 사용", "共有版を使用", "使用共享版本"],
        "Keep draft and retry" => [
            "초안 유지 후 재시도",
            "下書きを保持して再試行",
            "保留草稿并重试",
        ],
        "Confirm replace shared with draft" => [
            "초안으로 공유 내용 교체 확정",
            "下書きで共有内容を置き換える",
            "确认用草稿替换共享内容",
        ],
        "Discard draft and leave" => [
            "초안 폐기 후 나가기",
            "下書きを破棄して退出",
            "丢弃草稿并退出",
        ],
        "Confirm discard live draft" => [
            "실시간 초안 폐기 확정",
            "ライブの下書き破棄を確定",
            "确认丢弃实时草稿",
        ],
        "Save synced version to project" => [
            "동기화한 내용을 프로젝트에 저장",
            "同期した内容をプロジェクトへ保存",
            "将同步内容保存到项目",
        ],
        "Leave live session" => [
            "실시간 세션 나가기",
            "ライブセッションを退出",
            "退出实时会话",
        ],
        "Triggers" => ["트리거", "トリガー", "触发器"],
        "Secrets" => ["비밀값", "シークレット", "密钥"],
        "Integration" => ["통합 검증", "統合チェック", "集成检查"],
        "Merge & rebase" => ["병합과 리베이스", "マージとリベース", "合并与变基"],
        "Processes" => ["프로세스", "プロセス", "进程"],
        "AI usage" => ["AI 사용량", "AI 使用量", "AI 用量"],
        "Files" => ["파일", "ファイル", "文件"],
        "Projects" => ["프로젝트", "プロジェクト", "项目"],
        "Branches & commit" => ["브랜치와 커밋", "ブランチとコミット", "分支与提交"],
        "Remotes & GitHub" => [
            "원격 저장소와 GitHub",
            "リモートと GitHub",
            "远程仓库与 GitHub",
        ],
        "Claude & Gemini" => ["Claude와 Gemini", "Claude と Gemini", "Claude 与 Gemini"],
        "Mission control" => ["AI 관제", "AI 管理", "AI 控制台"],
        "Worktrees" => ["작업 트리", "ワークツリー", "工作树"],
        "Environment" => ["개발 환경", "開発環境", "开发环境"],
        "Workflows" => ["자동화", "ワークフロー", "工作流"],
        "History" => ["기록", "履歴", "历史"],
        "Backups" => ["백업", "バックアップ", "备份"],
        "Extensions" => ["확장 기능", "拡張機能", "扩展"],
        "What would you like to do?" => [
            "무엇을 하고 싶으세요?",
            "何をしたいですか？",
            "你想做什么？",
        ],
        "Not found" => ["찾을 수 없음", "見つかりません", "未找到"],
        "Selection applies only to this window. Reopen the project to reload settings." => [
            "이 창에만 적용했습니다. 프로젝트를 다시 열면 저장된 설정을 불러옵니다.",
            "このウィンドウだけに適用しました。プロジェクトを開き直すと保存済みの設定に戻ります。",
            "仅在当前窗口生效。重新打开项目可加载已保存的设置。",
        ],
        "Refresh tools" => ["다시 찾기", "再検索", "重新查找"],
        "Tool found. Sign-in was not checked." => [
            "도구를 찾았습니다. 로그인 상태는 확인하지 않았습니다.",
            "ツールを検出しました。ログインは未確認です。",
            "已找到工具，尚未检查登录状态。",
        ],
        "Tool list refreshed. Sign-in was not checked." => [
            "목록을 갱신했습니다. 로그인 상태는 확인하지 않았습니다.",
            "一覧を更新しました。ログインは未確認です。",
            "列表已刷新，尚未检查登录状态。",
        ],
        "Tool not found. Choose another AI or refresh after installing it." => [
            "선택한 AI를 찾지 못했습니다. 다른 AI를 고르거나 설치 후 다시 찾아보세요.",
            "別の AI を選ぶか、インストール後に再検索してください。",
            "未找到所选 AI。请选择其他 AI 或安装后重新查找。",
        ],
        "Review your request" => ["전송 전 확인", "送信前に確認", "发送前确认"],
        "Choose an AI to review your message. Nothing is sent yet." => [
            "AI를 고르고 내용을 확인하세요. 아직 전송되지 않습니다.",
            "AI を選んで内容を確認してください。まだ送信されません。",
            "选择 AI 并检查内容。此时不会发送。",
        ],
        "Developer settings" => ["개발자 설정", "開発者設定", "开发者设置"],
        "Hide developer settings" => ["개발자 설정 접기", "開発者設定を閉じる", "收起开发者设置"],
        "Answer ready" => ["답변 도착", "回答が届きました", "回复已就绪"],
        "Request failed" => ["요청 실패", "リクエスト失敗", "请求失败"],
        "Request stopped" => ["요청 중지됨", "リクエスト停止", "请求已停止"],
        "Stop failed" => ["중지 실패", "停止失敗", "停止失败"],
        "View latest answer" => ["최근 답변 보기", "最新の回答を見る", "查看最新回复"],
        "View request" => ["요청 보기", "依頼を見る", "查看请求"],
        "AI chat" => ["AI 대화", "AI チャット", "AI 对话"],
        "All tools" => ["전체 도구", "すべてのツール", "全部工具"],
        "Workspace overview" => ["작업 공간", "ワークスペース", "工作区"],
        "Sending may incur charges. Confirm to send." => [
            "전송 시 요금이 발생할 수 있습니다. 확인 후 전송하세요.",
            "料金が発生する場合があります。確認して送信してください。",
            "发送可能产生费用，请确认后发送。",
        ],
        "Enter a prompt first" => [
            "요청 내용을 먼저 입력하세요.",
            "依頼内容を入力してください。",
            "请先输入请求内容。",
        ],
        "LOCAL WORKSPACE" => ["로컬 작업 공간", "ローカル作業スペース", "本地工作区"],
        "Quick access" => ["빠른 접근", "クイックアクセス", "快速访问"],
        "Reading folder…" => [
            "폴더 읽는 중…",
            "フォルダーを読み込み中…",
            "正在读取文件夹…",
        ],
        "EXPLORER" => ["파일 탐색기", "エクスプローラー", "文件浏览器"],
        "TERMINAL" => ["터미널", "ターミナル", "终端"],
        "SERVICES" => ["서비스", "サービス", "服务"],
        "PROJECT SESSIONS" => ["프로젝트 세션", "プロジェクトのセッション", "项目会话"],
        "Open folder" => ["폴더 열기", "フォルダーを開く", "打开文件夹"],
        "↑  Parent folder" => ["↑  상위 폴더", "↑  親フォルダー", "↑  上级文件夹"],
        "Overview" => ["개요", "概要", "概览"],
        "Find" => ["찾기", "検索", "查找"],
        "Previous" => ["이전", "前へ", "上一个"],
        "Next" => ["다음", "次へ", "下一个"],
        "Done" => ["완료", "完了", "完成"],
        "Revert" => [
            "저장된 내용으로 되돌리기",
            "保存済みの内容に戻す",
            "恢复到已保存内容",
        ],
        "Save" => ["저장", "保存", "保存"],
        "Refresh" => ["새로고침", "更新", "刷新"],
        "Remember" => ["작업 공간 기억", "作業スペースを記憶", "记住工作区"],
        "● Unsaved" => ["● 저장 안 됨", "● 未保存", "● 未保存"],
        "tmux connection failed. Check the output or open a persistent shell." => [
            "tmux 연결 실패 · 출력을 확인하거나 지속 셸을 여세요.",
            "tmux 接続失敗 · 出力を確認するか永続シェルを開いてください。",
            "tmux 连接失败，请检查输出或打开持久终端。",
        ],
        "Open persistent shell" => ["지속 셸 열기", "永続シェルを開く", "打开持久终端"],
        "Reconnect persistent shell" => {
            ["지속 셸 재접속", "永続シェルに再接続", "重新连接持久终端"]
        }
        "Optional tmux · one shell per project · keeps running after Kitweft closes" => [
            "선택 기능 tmux · 프로젝트당 한 개 · 앱 종료 후에도 실행됩니다",
            "任意の tmux · プロジェクトごとに 1 件 · アプリ終了後も実行",
            "可选 tmux · 每个项目一个 · 退出应用后继续运行",
        ],
        "tmux · Close to detach · type exit to end the shell" => [
            "tmux · 탭을 닫으면 연결 해제 · 셸 종료는 exit 입력",
            "tmux · 閉じると切断 · 終了するには exit を入力",
            "tmux · 关闭标签仅断开连接 · 输入 exit 结束终端",
        ],
        "Start shell" => ["셸 시작", "シェルを開始", "启动 Shell"],
        "Terminal" => ["터미널", "ターミナル", "终端"],
        "+ Shell" => ["+ 셸", "+ シェル", "+ Shell"],
        "Close tab" => ["탭 닫기", "タブを閉じる", "关闭标签页"],
        "Hide" => ["숨기기", "隠す", "隐藏"],
        "Services" => ["서비스", "サービス", "服务"],
        "Run service" => ["서비스 실행", "サービスを実行", "运行服务"],
        "Stop" => ["중지", "停止", "停止"],
        "Interrupt" => ["중단", "中断", "中断"],
        "Send" => ["보내기", "送信", "发送"],
        "Logs" => ["로그", "ログ", "日志"],
        "Reuse" => ["재사용", "再利用", "复用"],
        "Review again" => ["다시 검토", "再確認", "重新审查"],
        "GitHub release for this channel" => [
            "선택한 채널의 GitHub 릴리스",
            "選択チャンネルの GitHub リリース",
            "当前渠道的 GitHub 版本",
        ],
        "Owner/repository · explicit trusted source" => [
            "소유자/저장소 · 신뢰하는 출처 직접 지정",
            "所有者/リポジトリ · 信頼できる出所を指定",
            "所有者/仓库 · 指定可信来源",
        ],
        "Review GitHub release" => [
            "GitHub 릴리스 검토",
            "GitHub リリースを確認",
            "查看 GitHub 版本",
        ],
        "Existing absolute downloads directory" => [
            "기존 다운로드 절대 경로",
            "既存のダウンロード用絶対パス",
            "现有下载目录的绝对路径",
        ],
        "Prepare download" => ["다운로드 준비", "ダウンロードを準備", "准备下载"],
        "Confirm download" => ["다운로드 확정", "ダウンロードを確定", "确认下载"],
        "A checksum detects changed bytes. Verify the publisher before installation." => [
            "체크섬은 파일 변경만 감지합니다. 설치 전에 게시자를 확인하세요.",
            "チェックサムはファイルの変更を検出します。インストール前に公開元を確認してください。",
            "校验和仅检测文件变化。安装前请核实发布者。",
        ],
        "Tool activity" => ["도구 실행 기록", "ツールの実行履歴", "工具活动"],
        "Hide activity" => ["기록 숨기기", "履歴を隠す", "隐藏记录"],
        "No confirmed tool requests" => [
            "승인한 도구 요청이 없습니다",
            "承認済みのツール要求はありません",
            "暂无已确认的工具请求",
        ],
        "Delegated worktree edits" => [
            "역할에 위임한 작업 트리 편집",
            "ロールに委任した作業ツリーの編集",
            "委派给角色的工作树编辑",
        ],
        "Protected service · terminal input and output disabled" => [
            "보호 서비스 · 터미널 입출력 비활성화",
            "保護サービス · 端末の入出力は無効です",
            "受保护服务 · 终端输入和输出已禁用",
        ],
        "Load profile" => ["실행 설정 불러오기", "実行設定を読み込む", "加载运行配置"],
        "Trust & inspect Git" => ["신뢰 후 Git 확인", "信頼して Git を確認", "信任并检查 Git"],
        "Trust & diagnose Rust" => [
            "신뢰 후 Rust 진단",
            "信頼して Rust を診断",
            "信任并运行 Rust 诊断",
        ],
        "Hunks" => ["변경 구간", "変更範囲", "变更区块"],
        "Staged hunks" => ["Stage된 구간", "ステージ済みの変更範囲", "已暂存的区块"],
        "Create branch worktree" => [
            "브랜치 작업 트리 만들기",
            "ブランチのワークツリーを作成",
            "创建分支工作树",
        ],
        "Confirm remove" => ["삭제 확인", "削除を確定", "确认移除"],
        "Remove" => ["삭제", "削除", "移除"],
        "Cancel" => ["취소", "キャンセル", "取消"],
        "Review required" => ["검토 필요", "要確認", "需要审查"],
        "Local branches" => ["로컬 브랜치", "ローカルブランチ", "本地分支"],
        "Review index" => ["Stage 내용 검토", "ステージ内容を確認", "审查暂存内容"],
        "Groups" => ["그룹", "グループ", "分组"],
        "Bookmark" => ["북마크", "ブックマーク", "书签"],
        "Local settings backups" => [
            "로컬 설정 백업",
            "ローカル設定のバックアップ",
            "本地设置备份",
        ],
        "Back up now" => ["지금 백업", "今すぐバックアップ", "立即备份"],
        "Restore this file" => ["이 파일 복원", "このファイルを復元", "恢复此文件"],
        "Refresh history" => ["기록 새로고침", "履歴を更新", "刷新历史"],
        "Changed files" => ["변경 파일", "変更ファイル", "更改文件"],
        "Staged" => ["스테이지됨", "ステージ済み", "已暂存"],
        "Unstaged" => ["미스테이지", "未ステージ", "未暂存"],
        "Check ports" => ["포트 확인", "ポートを確認", "检查端口"],
        "Review mission" => ["작업 관제", "ミッションを確認", "查看任务"],
        "Remotes" => ["원격 저장소", "リモート", "远程仓库"],
        "Last opened" => ["마지막 열기", "前回開いた日時", "上次打开"],
        "Last file change" => ["최근 파일 수정", "最新のファイル更新", "最近文件修改"],
        "Just now" => ["방금", "たった今", "刚刚"],
        "Check clock" => ["시계 확인", "時計を確認", "检查时钟"],
        "m ago" => ["분 전", "分前", "分钟前"],
        "h ago" => ["시간 전", "時間前", "小时前"],
        "d ago" => ["일 전", "日前", "天前"],
        "Review stash" => ["임시 저장 검토", "スタッシュを確認", "预览储藏"],
        "Confirm stash" => ["임시 저장 확정", "スタッシュを作成", "确认储藏"],
        "Staged changes" => ["스테이지한 변경", "ステージ済みの変更", "已暂存的更改"],
        "Unstaged changes" => ["스테이지하지 않은 변경", "未ステージの変更", "未暂存的更改"],
        "Stash saved tracked changes and reset them to HEAD. Untracked files and unsaved editor text are excluded." => {
            [
                "추적 중인 파일의 변경을 임시 저장하고 HEAD로 되돌립니다. 미추적 파일과 편집기에서 저장하지 않은 내용은 제외됩니다.",
                "追跡中の変更をスタッシュし HEAD に戻します。未追跡ファイルと未保存の編集は除外します。",
                "储藏已跟踪文件的更改并恢复到 HEAD。不含未跟踪文件和未保存的编辑。",
            ]
        }
        "Create tag" => ["태그 만들기", "タグを作成", "创建标签"],
        "Validate" => ["검증", "検証", "验证"],
        "Run" => ["실행", "実行", "运行"],
        "Retry failed task" => [
            "실패 작업 다시 시도",
            "失敗したタスクを再試行",
            "重试失败任务",
        ],
        "Development environment" => ["개발 환경", "開発環境", "开发环境"],
        "Compare" => ["비교", "比較", "比较"],
        "Save snapshot" => ["스냅샷 저장", "スナップショットを保存", "保存快照"],
        "Tools" => ["도구", "ツール", "工具"],
        "Dependencies" => ["의존성", "依存関係", "依赖项"],
        "Changes" => ["변경 사항", "変更", "更改"],
        "Switch" => ["전환", "切り替え", "切换"],
        "Current" => ["현재", "現在", "当前"],
        "Group" => ["그룹", "グループ", "分组"],
        "Open" => ["열기", "開く", "打开"],
        "Save group" => ["그룹 저장", "グループを保存", "保存分组"],
        "Git remotes" => ["Git 원격 저장소", "Git リモート", "Git 远程仓库"],
        "Clone into a new folder" => ["새 폴더에 복제", "新しいフォルダーに複製", "克隆到新文件夹"],
        "HTTPS or GitHub SSH URL" => [
            "HTTPS 또는 GitHub SSH 주소",
            "HTTPS または GitHub SSH URL",
            "HTTPS 或 GitHub SSH 地址",
        ],
        "New folder name inside this workspace" => [
            "작업 공간 안의 새 폴더 이름",
            "作業スペース内の新しいフォルダー名",
            "工作区内的新文件夹名",
        ],
        "Clone" => ["복제", "複製", "克隆"],
        "Fetch" => ["가져오기", "フェッチ", "获取"],
        "Pull fast-forward" => ["Fast-forward Pull", "早送りでプル", "快进拉取"],
        "Review push" => ["Push 대상 확인", "プッシュ先を確認", "检查推送目标"],
        "Confirm push" => ["Push 실행", "プッシュを実行", "执行推送"],
        "GitHub PR / CI" => ["GitHub PR / CI", "GitHub PR / CI", "GitHub PR / CI"],
        "Open pull requests" => [
            "열린 Pull Request",
            "未完了のプルリクエスト",
            "未关闭的拉取请求",
        ],
        "Recent checks" => ["최근 검사", "最近のチェック", "最近的检查"],
        "AI providers" => ["AI 공급자", "AI プロバイダー", "AI 提供方"],
        "Installed model" => ["설치된 모델", "インストール済みモデル", "已安装模型"],
        "Find local models" => ["로컬 모델 찾기", "ローカルモデルを検索", "查找本地模型"],
        "Shared tool installations" => ["공유 개발 도구 관리", "共有ツール管理", "共享工具管理"],
        "Review versions" => ["설치 목록 검토", "一覧を確認", "查看版本"],
        "Review install" => ["설치 검토", "インストールを確認", "预览安装"],
        "Review upgrade" => ["업데이트 검토", "更新を確認", "预览更新"],
        "Review uninstall" => ["제거 검토", "削除を確認", "预览卸载"],
        "Prepare manager command" => ["서비스에 명령 준비", "サービスで準備", "准备管理命令"],
        "Inspect installed versions. No installation requested." => [
            "설치된 버전만 확인합니다.",
            "インストール済みバージョンを確認します。",
            "仅查看已安装版本。",
        ],
        "Changes the shared Homebrew installation. Dependencies and other projects may be affected." => {
            [
                "공유 Homebrew 설치를 변경합니다. 의존성과 다른 프로젝트에 영향을 줄 수 있습니다.",
                "共有 Homebrew と他のプロジェクトに影響する場合があります。",
                "会更改共享 Homebrew 安装，可能影响依赖及其他项目。",
            ]
        }
        "Removes a shared runtime. Other projects using it may stop working." => [
            "공유 런타임을 삭제하면 이를 사용하는 다른 프로젝트가 작동하지 않을 수 있습니다.",
            "共有ランタイムの削除で他のプロジェクトが動作しなくなる恐れがあります。",
            "卸载共享运行时可能导致其他项目无法运行。",
        ],
        "Changes the user tool installation. May download software, run installers and affect other projects." => {
            [
                "사용자 도구 설치를 변경합니다. 다운로드와 설치 프로그램 실행이 발생하며 다른 프로젝트에 영향을 줄 수 있습니다.",
                "ダウンロードやインストールで他のプロジェクトに影響する場合があります。",
                "更改用户工具安装，可能下载并执行安装程序，影响其他项目。",
            ]
        }
        "Finish typing before switching providers" => [
            "입력 중인 글자를 확정한 뒤 공급자를 바꾸세요",
            "文字入力を確定してからプロバイダーを変更してください",
            "请先完成输入再切换提供方",
        ],
        "Requested model" => ["요청 모델", "指定モデル", "请求模型"],
        "Optional provider/model" => [
            "공급자/모델 (선택)",
            "プロバイダー/モデル（任意）",
            "提供方/模型（可选）",
        ],
        "Model (blank for CLI default)" => [
            "모델 (비우면 CLI 기본값)",
            "モデル（空欄は CLI 既定値）",
            "模型（留空使用 CLI 默认值）",
        ],
        "Select local model" => ["로컬 모델 선택", "ローカルモデルを選択", "选择本地模型"],
        "Checking local models" => [
            "로컬 모델 확인 중",
            "ローカルモデルを確認中",
            "正在检查本地模型",
        ],
        "No local models found" => [
            "로컬 모델 없음",
            "ローカルモデルがありません",
            "未找到本地模型",
        ],
        "Local models" => ["로컬 모델", "ローカルモデル", "本地模型"],
        "Model changed. Refresh the list." => [
            "모델이 바뀌었습니다. 목록을 다시 조회하세요.",
            "モデルが変更されました。一覧を更新してください。",
            "模型已更改，请刷新列表。",
        ],
        "Model list unavailable" => [
            "모델 목록을 읽을 수 없음",
            "モデル一覧を取得できません",
            "无法读取模型列表",
        ],
        "Clear the open draft before choosing a model" => [
            "모델 선택 전에 열린 초안을 지우세요",
            "モデル選択前に下書きを消去してください",
            "选择模型前请清除草稿",
        ],
        "Local model selected" => [
            "로컬 모델 선택됨",
            "ローカルモデルを選択しました",
            "已选择本地模型",
        ],
        "Choose a local model before sending" => [
            "전송 전에 로컬 모델을 선택하세요",
            "送信前にローカルモデルを選択してください",
            "发送前请选择本地模型",
        ],
        "New chat" => ["새 대화", "新しいチャット", "新建聊天"],
        "Usage" => ["사용량", "使用量", "使用量"],
        "Ask" => ["질문", "質問", "提问"],
        "Edit project" => ["프로젝트 수정", "プロジェクトを編集", "编辑项目"],
        "Clear draft" => ["초안 지우기", "下書きを消去", "清除草稿"],
        "Decline" => ["거부", "拒否", "拒绝"],
        "Allow once" => ["한 번 허용", "一度許可", "允许一次"],
        "Harness status" => ["하네스 상태", "ハーネスの状態", "Harness 状态"],
        "Read handoff" => ["인계 읽기", "引き継ぎを読む", "读取交接信息"],
        "Language" => ["언어", "言語", "语言"],
        "English" => ["영어", "英語", "英语"],
        "Select a file to edit. Git runs only when you choose Trust & inspect Git." => [
            "파일을 선택해 편집하세요. 신뢰 후 Git 확인을 선택할 때만 Git이 실행됩니다.",
            "ファイルを選択して編集してください。「信頼して Git を確認」を選んだときだけ Git が実行されます。",
            "选择文件进行编辑。只有选择信任并检查 Git 时才会运行 Git。",
        ],
        "Ask about this workspace" => [
            "작업 공간에 관해 질문하기",
            "作業スペースについて質問",
            "询问此工作区",
        ],
        "Workspace diff" => ["작업 공간 변경 내용", "作業スペースの差分", "工作区差异"],
        "Read-only response · Usage shown when reported" => [
            "읽기 전용 응답 · 제공된 사용량만 표시",
            "読み取り専用の応答 · 報告された使用量のみ表示",
            "只读回复 · 仅显示已报告的用量",
        ],
        "AI edit" => ["AI 수정", "AI 編集", "AI 编辑"],
        "Accessible repositories" => [
            "접근 가능한 저장소",
            "アクセス可能なリポジトリ",
            "可访问的仓库",
        ],
        "Account / organizations" => ["계정 / 조직", "アカウント・組織", "账户和组织"],
        "Add node" => ["노드 추가", "ノードを追加", "添加节点"],
        "Add role" => ["역할 추가", "役割を追加", "添加角色"],
        "Next approval" => ["다음 승인 요청", "次の承認依頼", "下一项审批"],
        "View active Codex turn" => [
            "진행 중인 Codex 작업 보기",
            "進行中の Codex ターンを表示",
            "查看正在进行的 Codex 任务",
        ],
        "Task stage" => ["단계", "段階", "阶段"],
        "Independent tasks" => ["독립 작업", "独立タスク", "独立任务"],
        "Task memory" => ["작업별 기억", "タスクメモリ", "任务记忆"],
        "Isolated edit" => ["격리된 편집", "隔離編集", "隔离编辑"],
        "Read-only tools" => ["읽기 전용 도구", "読み取り専用ツール", "只读工具"],
        "Blocking tasks" => ["차단 원인", "ブロックの原因", "阻塞原因"],
        "Dependent tasks waiting" => [
            "대기 중인 후속 작업",
            "待機中の後続タスク",
            "等待中的后续任务",
        ],
        "Review interrupted task" => ["중단된 작업 보기", "中断したタスクを見る", "查看中断的任务"],
        "Blocked or interrupted" => ["차단·중단", "ブロック・中断", "受阻或中断"],
        "Git was not found. You can still edit and save files." => [
            "Git을 찾지 못했습니다. 파일 편집과 저장은 계속할 수 있습니다.",
            "Git が見つかりません。ファイルの編集と保存は引き続き可能です。",
            "未找到 Git。仍可编辑和保存文件。",
        ],
        "Select a file to edit." => [
            "편집할 파일을 선택하세요.",
            "編集するファイルを選択してください。",
            "请选择要编辑的文件。",
        ],
        "Git installation guide" => ["Git 설치 안내", "Git インストールガイド", "Git 安装指南"],
        "Check Git again" => ["Git 다시 찾기", "Git を再検出", "重新检测 Git"],
        "Git status not checked" => ["Git 상태 미확인", "Git の状態は未確認", "尚未检查 Git 状态"],
        "Last local Git check" => [
            "최근 로컬 Git 확인",
            "前回のローカル Git 確認",
            "上次本地 Git 检查",
        ],
        "Failed or cancelled" => ["실패 또는 취소", "失敗またはキャンセル", "失败或取消"],
        "Next ready task" => ["다음 준비된 작업", "次の準備済みタスク", "下一项就绪任务"],
        "Waiting for" => ["선행 작업 대기", "待機対象", "正在等待"],
        "Approval required" => ["승인 필요", "承認が必要", "需要审批"],
        "Waiting" => ["대기 중", "待機中", "等待中"],
        "Ready" => ["준비됨", "準備完了", "已就绪"],
        "Running" => ["실행 중", "実行中", "运行中"],
        "Complete" => ["완료", "完了", "已完成"],
        "Failed" => ["실패", "失敗", "失败"],
        "Cancelled" => ["취소됨", "キャンセル済み", "已取消"],
        "Blocked" => ["차단됨", "ブロック中", "受阻"],
        "Hide role draft" => ["역할 초안 숨기기", "ロールの下書きを隠す", "隐藏角色草稿"],
        "Apply or clear the model draft first" => [
            "모델 초안을 먼저 적용하거나 지우세요",
            "モデルの下書きを適用または消去してください",
            "请先应用或清除模型草稿",
        ],
        "Add rule" => ["규칙 추가", "ルールを追加", "添加规则"],
        "Inputs" => ["선행 작업", "先行タスク", "前置任务"],
        "Select input" => ["선행 작업 선택", "先行タスクを選択", "选择前置任务"],
        "Selected input" => ["선택됨", "選択済み", "已选择"],
        "Add after inputs" => [
            "선행 작업 뒤에 추가",
            "先行タスクの後に追加",
            "在前置任务后添加",
        ],
        "Task notes cannot be forwarded" => [
            "작업 전용 메모는 전달할 수 없습니다",
            "タスク専用メモは転送できません",
            "无法转发任务专用备注",
        ],
        "Select roles on the left to receive their results" => [
            "왼쪽에서 결과를 받을 선행 역할을 선택하세요",
            "左側で結果を受け取る先行ロールを選択してください",
            "在左侧选择要接收其结果的前置角色",
        ],
        "Apply rename" => ["이름 변경 적용", "名前変更を適用", "应用重命名"],
        "Apply replace" => ["치환 적용", "置換を適用", "应用替换"],
        "Apply reviewed ignore" => [
            "검토한 제외 규칙 적용",
            "確認した除外設定を適用",
            "应用已检查的忽略规则",
        ],
        "Apply reviewed origin" => [
            "검토한 원격 적용",
            "確認したリモートを適用",
            "应用已检查的远程地址",
        ],
        "Apply to buffer" => ["편집기에 적용", "バッファーに適用", "应用到编辑区"],
        "Arm" => ["활성화", "有効化", "启用"],
        "Attach to selected mission task" => [
            "선택 작업에 연결",
            "選択したタスクに関連付け",
            "关联到所选任务",
        ],
        "Attach to selected role" => [
            "선택 역할에 연결",
            "選択した役割に関連付け",
            "关联到所选角色",
        ],
        "Auto" => ["자동", "自動", "自动"],
        "Back" => ["뒤로", "戻る", "返回"],
        "Back up for sharing" => ["공유용 백업", "共有用にバックアップ", "创建共享备份"],
        "Broadcast preview" => ["동시 입력 미리보기", "一斉入力をプレビュー", "预览同步输入"],
        "Build team" => ["팀 구성", "チームを編成", "组建团队"],
        "Cancel author change" => ["작성자 변경 취소", "作成者変更を中止", "取消作者更改"],
        "Cancel edit" => ["편집 취소", "編集を中止", "取消编辑"],
        "Cancel fork" => ["분기 취소", "分岐を中止", "取消分支"],
        "Cancel preview" => ["미리보기 취소", "プレビューを中止", "取消预览"],
        "Cancel rename" => ["이름 변경 취소", "名前変更を中止", "取消重命名"],
        "Check port" => ["포트 확인", "ポートを確認", "检查端口"],
        "Check supervisor" => ["관리 프로세스 확인", "監視プロセスを確認", "检查管理进程"],
        "Claude Code" => ["Claude Code", "Claude Code", "Claude Code"],
        "Clear fields" => ["입력 지우기", "入力を消去", "清空输入"],
        "Clear note draft" => ["메모 초안 지우기", "メモの下書きを消去", "清除笔记草稿"],
        "Clear references" => ["참조 지우기", "参照を消去", "清除引用"],
        "Close file" => ["파일 닫기", "ファイルを閉じる", "关闭文件"],
        "Compare selected local clones" => [
            "선택한 로컬 복제 비교",
            "選択したローカル複製を比較",
            "比较所选本地克隆",
        ],
        "Confirm GitHub CLI account switch" => [
            "GitHub CLI 계정 전환 확인",
            "GitHub CLI のアカウント切替を確定",
            "确认切换 GitHub CLI 账户",
        ],
        "Confirm batch Clone" => ["일괄 복제 확인", "一括複製を確定", "确认批量克隆"],
        "Confirm batch Fetch" => ["일괄 가져오기 확인", "一括フェッチを確定", "确认批量获取"],
        "Confirm fork" => ["분기 확인", "分岐を確定", "确认分支"],
        "Confirm import or update" => [
            "가져오기·업데이트 확인",
            "インポート・更新を確定",
            "确认导入或更新",
        ],
        "Confirm issue handoff" => ["이슈 인계 확인", "Issue の引き継ぎを確定", "确认议题交接"],
        "Confirm launch" => ["실행 확인", "起動を確定", "确认启动"],
        "Confirm load" => ["불러오기 확인", "読み込みを確定", "确认加载"],
        "Confirm new execution" => ["새 실행 확인", "新しい実行を確定", "确认新执行"],
        "Confirm observed failure" => [
            "확인된 실패 확정",
            "確認した失敗を確定",
            "确认已观察到的失败",
        ],
        "Confirm observed success" => [
            "확인된 성공 확정",
            "確認した成功を確定",
            "确认已观察到的成功",
        ],
        "Confirm removal" => ["삭제 확인", "削除を確定", "确认删除"],
        "Confirm replacement" => ["교체 확인", "置換を確定", "确认替换"],
        "Confirm reset" => ["초기화 확인", "リセットを確定", "确认重置"],
        "Confirm restore this file" => [
            "이 파일 복원 확인",
            "このファイルの復元を確定",
            "确认恢复此文件",
        ],
        "Confirm rollback" => ["되돌리기 확인", "ロールバックを確定", "确认回滚"],
        "Confirm send" => ["전송 확인", "送信を確定", "确认发送"],
        "Confirm stage first merge" => [
            "첫 병합 Stage 확인",
            "最初のマージのステージを確定",
            "确认首次合并暂存",
        ],
        "Confirm stage merge" => ["병합 Stage 확인", "マージのステージを確定", "确认合并暂存"],
        "Confirm this launch" => ["이 실행 확인", "この起動を確定", "确认此次启动"],
        "Confirm verified download" => [
            "검증된 다운로드 확인",
            "検証済みダウンロードを確定",
            "确认已验证的下载",
        ],
        "Continue after resolving" => ["해결 후 계속", "解決後に続行", "解决后继续"],
        "Copy handoff" => ["인계 내용 복사", "引き継ぎをコピー", "复制交接内容"],
        "Create reviewed item" => ["검토한 항목 생성", "確認した項目を作成", "创建已检查的项目"],
        "Current file" => ["현재 파일", "現在のファイル", "当前文件"],
        "Proposed file" => ["변경할 내용", "変更後の内容", "拟议内容"],
        "Change project version" => [
            "프로젝트 버전 변경",
            "プロジェクトのバージョンを変更",
            "更改项目版本",
        ],
        "Changes this project only. No tool is installed." => [
            "이 프로젝트의 설정만 바꿉니다. 도구를 설치하지 않습니다.",
            "このプロジェクトの設定のみ変更します。ツールはインストールしません。",
            "仅更改此项目的配置，不安装工具。",
        ],
        "Review the project version file before applying" => [
            "적용 전에 버전 파일을 확인하세요",
            "適用前にバージョンファイルを確認してください",
            "应用前请检查版本文件",
        ],
        "Version file saved. Refresh to check the active tool." => [
            "버전 파일을 저장했습니다. 새로고침으로 적용된 도구를 확인하세요.",
            "保存しました。更新して有効なツールを確認してください。",
            "版本文件已保存，请刷新以检查活动工具。",
        ],
        "Create reviewed pin" => [
            "검토한 버전 고정 생성",
            "確認したバージョン固定を作成",
            "创建已检查的版本固定",
        ],
        "Create safety checkpoint" => [
            "안전 백업 생성",
            "安全なチェックポイントを作成",
            "创建安全检查点",
        ],
        "Deployments / releases" => ["배포 / 릴리스", "デプロイ・リリース", "部署和发布"],
        "Detach profile" => [
            "프로필 연결 해제",
            "プロフィールの関連付けを解除",
            "取消关联配置",
        ],
        "Detach task note" => [
            "작업 메모 연결 해제",
            "タスクメモの関連付けを解除",
            "取消关联任务笔记",
        ],
        "Discard draft" => ["초안 버리기", "下書きを破棄", "丢弃草稿"],
        "Draft workflow" => ["워크플로 초안", "ワークフローの下書き", "工作流草稿"],
        "Edit instruction" => ["지시문 편집", "指示を編集", "编辑指令"],
        "Edit node" => ["노드 편집", "ノードを編集", "编辑节点"],
        "Esc" => ["Esc", "Esc", "Esc"],
        "Git / WebDAV" => ["Git / WebDAV", "Git / WebDAV", "Git / WebDAV"],
        "Checking local snapshot. No network request yet." => [
            "로컬 백업 확인 중 · 네트워크 요청 전",
            "ローカルバックアップを確認中・未送信",
            "正在检查本地备份，尚未发送",
        ],
        "Checking transfer…" => ["전송 확인 중…", "転送を確認中…", "正在检查传输…"],
        "HTTPS /ID.json or git+https://host/repo.git#ID" => [
            "HTTPS /ID.json 또는 git+https://host/repo.git#ID",
            "HTTPS /ID.json または git+https://host/repo.git#ID",
            "HTTPS /ID.json 或 git+https://host/repo.git#ID",
        ],
        "Exchange folder · existing absolute path" => [
            "교환 폴더 · 기존 폴더의 절대 경로",
            "交換フォルダーの絶対パス",
            "现有交换文件夹的绝对路径",
        ],
        "Use saved authentication" => [
            "저장된 인증 사용",
            "保存済みの認証を使用",
            "使用已保存的身份验证",
        ],
        "✓ Use saved authentication" => [
            "✓ 저장된 인증 사용",
            "✓ 保存済みの認証を使用",
            "✓ 使用已保存的身份验证",
        ],
        "Review upload" => ["업로드 검토", "アップロードを確認", "检查上传"],
        "Review download" => ["다운로드 검토", "ダウンロードを確認", "检查下载"],
        "Confirm transfer" => ["전송 확정", "転送を確定", "确认传输"],
        "Exchange with folder" => [
            "폴더와 백업 교환",
            "フォルダーとバックアップを交換",
            "与文件夹交换备份",
        ],
        "Export selected" => ["선택 항목 내보내기", "選択項目を書き出す", "导出所选项目"],
        "Fork relationship" => ["분기 관계", "分岐関係", "分支关系"],
        "Fork session" => ["세션 분기", "セッションを分岐", "分支会话"],
        "Gemini CLI" => ["Gemini CLI", "Gemini CLI", "Gemini CLI"],
        "Include folder" => ["폴더 포함", "フォルダーを含める", "包含文件夹"],
        "Independent" => ["독립 실행", "独立実行", "独立执行"],
        "Install reviewed version" => [
            "검토한 버전 설치",
            "確認した版をインストール",
            "安装已检查的版本",
        ],
        "Issues / Releases / Inbox" => [
            "이슈 / 릴리스 / 받은 편지함",
            "Issue・リリース・受信箱",
            "议题、发布和收件箱",
        ],
        "Keep" => ["유지", "維持", "保留"],
        "Imported · " => ["가져온 기록 · ", "インポート済み · ", "已导入 · "],
        "Keep local settings" => ["현재 설정 유지", "現在の設定を維持", "保留本地设置"],
        "Keep current command" => ["현재 명령 유지", "現在のコマンドを維持", "保留当前命令"],
        "Keep editor" => ["편집기 유지", "エディターを維持", "保留编辑器"],
        "Keep node" => ["노드 유지", "ノードを維持", "保留节点"],
        "Keep outcome" => ["결과 유지", "結果を維持", "保留结果"],
        "Keep recorded outcome" => ["기록된 결과 유지", "記録された結果を維持", "保留已记录结果"],
        "Keep result" => ["결과 유지", "結果を維持", "保留结果"],
        "Keep unknown and stop dependents" => [
            "미확인 유지 및 후속 중단",
            "不明のまま後続を停止",
            "保留未知并停止后续",
        ],
        "LFS status" => ["LFS 상태", "LFS の状態", "LFS 状态"],
        "Run comparison" => ["비교 실행", "比較を実行", "开始比较"],
        "Start and list tools" => [
            "서버 실행 후 목록 조회",
            "起動して一覧を取得",
            "启动并列出工具",
        ],
        "Check features" => ["기능 확인", "機能を確認", "检查功能"],
        "Starts the server to list tools only. No tool is called. The request is logged locally." => {
            [
                "서버를 실행해 도구 목록만 조회합니다. 개별 도구는 호출하지 않으며 요청 기록은 이 기기에 남습니다.",
                "サーバーを起動し一覧だけを取得します。ツールは呼び出さず、リクエストはこの端末に記録されます。",
                "启动服务器，仅获取工具列表。不调用工具，请求记录保留在本机。",
            ]
        }
        "Runs the program to check its available features." => [
            "프로그램을 실행해 지원하는 기능을 확인합니다.",
            "プログラムを起動して対応機能を確認します。",
            "运行程序以检查支持的功能。",
        ],
        "Review the executable and arguments before running." => [
            "실행할 프로그램과 옵션을 확인하세요.",
            "実行するプログラムと引数を確認してください。",
            "请检查将要运行的程序和参数。",
        ],
        "Launch now" => ["지금 실행", "今すぐ起動", "立即启动"],
        "Load" => ["불러오기", "読み込む", "加载"],
        "Load .gitignore" => [
            ".gitignore 불러오기",
            ".gitignore を読み込む",
            "加载 .gitignore",
        ],
        "Load clone parent for account" => [
            "계정의 복제 상위 폴더 불러오기",
            "アカウントの複製先フォルダーを読み込む",
            "加载账户克隆父目录",
        ],
        "Load installed declarations" => [
            "설치된 선언 불러오기",
            "インストール済みの宣言を読み込む",
            "加载已安装声明",
        ],
        "Load more sessions" => [
            "대화 목록 더 보기",
            "セッションをさらに表示",
            "加载更多会话",
        ],
        "Load older turns" => ["이전 대화 불러오기", "以前の会話を読み込む", "加载较早对话"],
        "Load role" => ["역할 불러오기", "役割を読み込む", "加载角色"],
        "Merge reviewed PR" => ["검토한 PR 병합", "確認した PR をマージ", "合并已检查的 PR"],
        "New folder" => ["새 폴더", "新しいフォルダー", "新建文件夹"],
        "New private Rust project" => [
            "새 개인 Rust 프로젝트",
            "新しい個人用 Rust プロジェクト",
            "新建私人 Rust 项目",
        ],
        "Next chunk" => ["다음 부분", "次の部分", "下一段"],
        "Observed failure" => ["확인된 실패", "確認した失敗", "已观察到的失败"],
        "Observed success" => ["확인된 성공", "確認した成功", "已观察到的成功"],
        "Open reviewed IDE selection" => [
            "검토한 IDE 선택 열기",
            "確認した IDE の選択を開く",
            "打开已检查的 IDE 选择",
        ],
        "Pause" => ["일시 중지", "一時停止", "暂停"],
        "Difficulty" => ["난이도", "難易度", "难度"],
        "Unspecified" => ["미지정", "未指定", "未指定"],
        "Role expertise" => ["역할 전문 분야", "役割の専門分野", "角色专长"],
        "Any difficulty" => ["모든 난이도", "すべての難易度", "所有难度"],
        "Routine" => ["단순 작업", "定型作業", "简单任务"],
        "Standard" => ["일반 작업", "標準作業", "常规任务"],
        "Complex" => ["복잡한 작업", "複雑な作業", "复杂任务"],
        "Suggest model" => ["모델 추천", "モデルを提案", "推荐模型"],
        "Clear filters" => ["필터 초기화", "フィルターを解除", "清除筛选"],
        "Prefer familiar" => [
            "익숙한 공급자 우선",
            "使い慣れた提供元を優先",
            "优先熟悉的提供方",
        ],
        "Prefer recorded cost" => ["기록된 비용 우선", "記録済みの費用を優先", "优先已记录成本"],
        "Prepare AI draft" => ["AI 초안 준비", "AI の下書きを準備", "准备 AI 草稿"],
        "Prepare AI work" => ["AI 작업 준비", "AI 作業を準備", "准备 AI 工作"],
        "Prepare IDE selection" => ["IDE 선택 준비", "IDE の選択を準備", "准备 IDE 选择"],
        "Prepare editable AI draft" => [
            "편집 가능한 AI 초안 준비",
            "編集可能な AI 下書きを準備",
            "准备可编辑的 AI 草稿",
        ],
        "Prepare profile launch" => ["프로필 실행 준비", "プロフィール起動を準備", "准备配置启动"],
        "Prepare service" => ["서비스 준비", "サービスを準備", "准备服务"],
        "Preview" => ["미리보기", "プレビュー", "预览"],
        "Preview Node" => [
            "Node 버전 미리보기",
            "Node のバージョンをプレビュー",
            "预览 Node 版本",
        ],
        "Preview Python" => [
            "Python 버전 미리보기",
            "Python のバージョンをプレビュー",
            "预览 Python 版本",
        ],
        "Preview Rust" => [
            "Rust 버전 미리보기",
            "Rust のバージョンをプレビュー",
            "预览 Rust 版本",
        ],
        "Preview action" => ["동작 미리보기", "操作をプレビュー", "预览操作"],
        "Preview chain" => ["시작 순서 미리보기", "起動順をプレビュー", "预览启动顺序"],
        "Preview editor paths" => [
            "편집기 경로 미리보기",
            "エディターのパスをプレビュー",
            "预览编辑器路径",
        ],
        "Preview failed output" => ["실패 출력 미리보기", "失敗出力をプレビュー", "预览失败输出"],
        "Preview file" => ["파일 미리보기", "ファイルをプレビュー", "预览文件"],
        "Selection imported" => [
            "선택한 버전을 가져왔습니다",
            "選択したバージョンを取り込みました",
            "已导入所选版本",
        ],
        "Selection file saved" => [
            "선택 파일을 저장했습니다",
            "選択ファイルを保存しました",
            "已保存选择文件",
        ],
        "Already selected" => [
            "이미 선택된 버전입니다",
            "選択済みのバージョンです",
            "已选择此版本",
        ],
        "Preview selection export" => [
            "선택값 내보내기 검토",
            "選択内容の書き出しを確認",
            "预览选择导出",
        ],
        "Preview selection import" => [
            "선택값 가져오기 검토",
            "選択内容の読み込みを確認",
            "预览选择导入",
        ],
        "Confirm selection file" => ["선택값 파일 확정", "選択ファイルを確定", "确认选择文件"],
        "Undo last selection import" => [
            "마지막 선택값 가져오기 되돌리기",
            "最後の選択内容の読み込みを元に戻す",
            "撤销上次选择导入",
        ],
        "Managed selection file" => [
            "관리 중인 선택값 파일",
            "管理対象の選択ファイル",
            "受管理的选择文件",
        ],
        "Preview groups" => ["그룹 미리보기", "グループをプレビュー", "预览分组"],
        "Preview import" => ["가져오기 미리보기", "インポートをプレビュー", "预览导入"],
        "Preview ordered integration" => [
            "순서별 통합 미리보기",
            "順序付き統合をプレビュー",
            "预览按序集成",
        ],
        "Preview project notes" => [
            "프로젝트 메모 미리보기",
            "プロジェクトメモをプレビュー",
            "预览项目笔记",
        ],
        "Preview replace" => ["치환 미리보기", "置換をプレビュー", "预览替换"],
        "Preview request" => ["요청 미리보기", "要求をプレビュー", "预览请求"],
        "Preview rollback" => ["되돌리기 미리보기", "ロールバックをプレビュー", "预览回滚"],
        "Previous chunk" => ["이전 부분", "前の部分", "上一段"],
        "Private file" => ["개인 파일", "非公開ファイル", "私人文件"],
        "Projects / security alerts" => [
            "프로젝트 / 보안 경고",
            "プロジェクト・セキュリティ警告",
            "项目和安全警报",
        ],
        "Read external" => ["외부 내용 읽기", "外部の内容を読む", "读取外部内容"],
        "Read saved list offline" => [
            "저장된 목록 오프라인으로 읽기",
            "保存済み一覧をオフラインで読む",
            "离线读取已存列表",
        ],
        "Possible move" => ["이동 후보", "移動先候補", "可能的移动位置"],
        " · Check the folder before saving. Project metadata only. Permissions stay separate." => {
            [
                " · 저장 전 폴더를 확인하세요. 프로젝트 정보만 연결하며 권한은 이전하지 않습니다.",
                " · 保存前にフォルダーを確認してください。権限は移行しません。",
                " · 保存前请确认文件夹。仅关联项目信息，不转移权限。",
            ]
        }
        "Reconnect" => ["다시 연결", "再接続", "重新连接"],
        "Refresh outcomes" => ["결과 새로고침", "結果を更新", "刷新结果"],
        "Refresh release assets" => ["릴리스 파일 새로고침", "リリース資産を更新", "刷新发布资源"],
        "Refresh state" => ["상태 새로고침", "状態を更新", "刷新状态"],
        "Refresh templates" => ["템플릿 새로고침", "テンプレートを更新", "刷新模板"],
        "Register" => ["등록", "登録", "注册"],
        "Register name" => ["이름 등록", "名前を登録", "注册名称"],
        "Release" => ["해제", "解放", "释放"],
        "Reload permissions" => ["권한 다시 읽기", "権限を再読込", "重新加载权限"],
        "Workspace permissions" => ["작업 공간 권한", "ワークスペース権限", "工作区权限"],
        "Everyone" => ["전체", "全員", "所有人"],
        "User" => ["사용자", "ユーザー", "用户"],
        "Mission roles" => ["미션 역할", "ミッションのロール", "任务角色"],
        "Automation" => ["자동화", "自動化", "自动化"],
        "Blocked by main checkout" => [
            "기본 작업 트리에서 차단",
            "メイン側でブロック",
            "主工作树已阻止",
        ],
        "No local block" => ["이곳에서는 미차단", "ローカル制限なし", "本地未阻止"],
        "Blocked for everyone" => ["전체 차단", "全員をブロック", "全部阻止"],
        "Standard checks" => ["기본 검사 적용", "標準の確認", "标准检查"],
        "Restriction updated" => [
            "권한 설정을 변경했습니다",
            "制限を更新しました",
            "已更新限制",
        ],
        "Block" => ["차단", "ブロック", "阻止"],
        "Unblock" => ["차단 해제", "ブロック解除", "解除阻止"],
        "Confirm block" => ["차단 확정", "ブロックを確定", "确认阻止"],
        "Confirm unblock" => ["차단 해제 확정", "解除を確定", "确认解除阻止"],
        "Editor file reads and search" => [
            "편집기 파일 읽기 및 검색",
            "エディターでの読み取りと検索",
            "编辑器文件读取和搜索",
        ],
        "Editor saves and replacements" => [
            "편집기 저장 및 바꾸기",
            "エディターでの保存と置換",
            "编辑器保存和替换",
        ],
        "Terminals and service commands" => [
            "터미널 및 서비스 명령",
            "端末とサービスのコマンド",
            "终端和服务命令",
        ],
        "Workflow and trigger commands" => [
            "워크플로 및 트리거 명령",
            "ワークフローとトリガーのコマンド",
            "工作流和触发器命令",
        ],
        "AI requests" => ["AI 요청", "AI リクエスト", "AI 请求"],
        "Codex workspace edits" => [
            "Codex 작업 공간 편집",
            "Codex ワークスペース編集",
            "Codex 工作区编辑",
        ],
        "Secret injection" => ["비밀값 전달", "シークレットの受け渡し", "注入密钥"],
        "External tool launches" => ["외부 도구 실행", "外部ツールの起動", "启动外部工具"],
        "Language server startup" => ["언어 서버 시작", "言語サーバーの起動", "启动语言服务器"],
        "Debug adapter startup" => [
            "디버그 어댑터 시작",
            "デバッグアダプターの起動",
            "启动调试适配器",
        ],
        "Git remote and GitHub connections" => [
            "Git 원격 및 GitHub 연결",
            "Git リモートと GitHub への接続",
            "Git 远程与 GitHub 连接",
        ],
        "Push and GitHub changes" => [
            "푸시 및 GitHub 변경",
            "プッシュと GitHub の変更",
            "推送与 GitHub 更改",
        ],
        "Outbound data handoff" => ["외부 데이터 전송", "外部へのデータ転送", "向外部传输数据"],
        "Discard handoff draft" => ["인계 초안 삭제", "引き継ぎ案を破棄", "丢弃交接草稿"],
        "Draft handoff" => ["인계 초안 만들기", "引き継ぎ案を作成", "起草交接"],
        "Finish or clear your draft before switching chats." => [
            "대화를 바꾸기 전에 작성 중인 내용을 마무리하거나 지워 주세요.",
            "チャットを切り替える前に下書きを仕上げるか消去してください。",
            "切换对话前，请先完成或清空草稿。",
        ],
        "Finish the open handoff draft first" => [
            "작성 중인 인계 초안을 먼저 마무리하세요",
            "編集中の引き継ぎを先に完了してください",
            "请先完成当前交接草稿",
        ],
        "Review this project draft. Nothing saved or sent." => [
            "프로젝트 인계 초안을 확인하세요. 아직 저장하거나 전송하지 않았습니다.",
            "プロジェクトの下書きを確認してください。未保存・未送信です。",
            "请检查项目交接草稿。尚未保存或发送。",
        ],
        "Local handoff notes" => ["로컬 인계 메모", "ローカル引き継ぎメモ", "本地交接备注"],
        "Available now" => ["현재 복원 가능", "現在利用可能", "当前可用"],
        "Review saved count" => ["저장 당시 개수", "保存時の件数", "保存时的数量"],
        "None saved" => ["저장된 항목 없음", "保存なし", "无保存项"],
        "Saved files unavailable" => [
            "저장한 파일을 열 수 없음",
            "保存したファイルを開けません",
            "无法打开已保存的文件",
        ],
        "Not recorded" => ["기록 없음", "記録なし", "未记录"],
        "Saved editor tabs" => [
            "저장한 편집기 탭",
            "保存したエディタータブ",
            "已保存的编辑器标签",
        ],
        "Terminals" => ["터미널", "ターミナル", "终端"],
        "AI sessions" => ["AI 세션", "AI セッション", "AI 会话"],
        "Read saved Codex conversation" => [
            "저장한 Codex 대화 읽기",
            "保存した Codex 会話を読む",
            "读取已保存的 Codex 对话",
        ],
        "Review saved tool" => [
            "저장한 도구 검토",
            "保存したツールを確認",
            "检查已保存的工具",
        ],
        "Selection restored. Nothing was launched." => [
            "선택만 복원했습니다. 도구를 실행하지 않았습니다.",
            "選択のみ復元しました。起動していません。",
            "已恢复选择。未启动工具。",
        ],
        "Open Codex sessions" => [
            "Codex 세션 열기",
            "Codex セッションを開く",
            "打开 Codex 会话",
        ],
        "Show session" => ["세션 보기", "セッションを表示", "查看会话"],
        "Live sessions" => [
            "현재 실행 중인 세션",
            "実行中のセッション",
            "正在运行的会话",
        ],
        "Session ended. No command was run." => [
            "종료된 세션입니다. 명령을 실행하지 않았습니다.",
            "セッションが終了しました。コマンドは実行していません。",
            "会话已结束。未执行命令。",
        ],
        "No live sessions in this window." => [
            "이 창에서 실행 중인 세션이 없습니다.",
            "このウィンドウに実行中のセッションはありません。",
            "此窗口中没有正在运行的会话。",
        ],
        "No saved summary. Choose Remember to save one." => [
            "저장된 요약이 없습니다. 작업 공간 기억을 선택하세요.",
            "保存した概要がありません。保存してください。",
            "尚无已保存的摘要。请选择记住。",
        ],
        "Saved counts are historical. Commands are never replayed." => [
            "저장 당시의 개수입니다. 명령은 자동으로 다시 실행되지 않습니다.",
            "保存時の件数です。コマンドは自動再実行されません。",
            "数量为保存时的记录。不会自动重新执行命令。",
        ],
        "Reload summary" => ["요약 다시 읽기", "要約を再読込", "重新加载摘要"],
        "Remember tabs" => ["탭 기억", "タブを記憶", "记住标签页"],
        "Remove exception" => ["예외 삭제", "例外を削除", "删除例外"],
        "Remove node" => ["노드 삭제", "ノードを削除", "删除节点"],
        "Remove registration" => ["등록 삭제", "登録を削除", "删除注册"],
        "Replace local copy" => ["로컬 사본 교체", "ローカルのコピーを置換", "替换本地副本"],
        "Replace shared copy" => ["공유 사본 교체", "共有コピーを置換", "替换共享副本"],
        "Request stop" => ["중단 요청", "停止を要求", "请求停止"],
        "Reserve loopback" => [
            "루프백 포트 예약",
            "ループバックポートを予約",
            "预留回环端口",
        ],
        "Restore tabs" => ["탭 복원", "タブを復元", "恢复标签页"],
        "Resume this step" => ["이 단계 재개", "この手順を再開", "继续此步骤"],
        "Review" => ["검토", "確認", "检查"],
        "Review .gitignore" => [".gitignore 검토", ".gitignore を確認", "检查 .gitignore"],
        "Review Issue" => ["이슈 검토", "Issue を確認", "检查议题"],
        "Review PR" => ["PR 검토", "PR を確認", "检查 PR"],
        "Review PR comment" => ["PR 댓글 검토", "PR コメントを確認", "检查 PR 评论"],
        "Review account switch" => ["계정 전환 검토", "アカウント切替を確認", "检查账户切换"],
        "Review batch Clone" => ["일괄 복제 검토", "一括複製を確認", "检查批量克隆"],
        "Review batch Fetch paths" => [
            "일괄 가져오기 경로 검토",
            "一括フェッチ先を確認",
            "检查批量获取路径",
        ],
        "Review branch delete" => ["브랜치 삭제 검토", "ブランチ削除を確認", "检查删除分支"],
        "Review cancel" => ["취소 검토", "取り消しを確認", "检查取消"],
        "Review catalog item" => ["목록 항목 검토", "カタログ項目を確認", "检查目录项目"],
        "Review change origin" => ["원격 변경 검토", "リモート変更を確認", "检查远程更改"],
        "Review cherry-pick" => ["체리픽 검토", "チェリーピックを確認", "检查挑选提交"],
        "Review connect origin" => ["원격 연결 검토", "リモート接続を確認", "检查连接远程"],
        "Review disconnect origin" => ["원격 연결 해제 검토", "リモート切断を確認", "检查断开远程"],
        "Review first merge" => ["첫 병합 검토", "最初のマージを確認", "检查首次合并"],
        "Copy comments" => ["의견 복사", "コメントをコピー", "复制评论"],
        "No comments to copy" => [
            "복사할 의견이 없습니다",
            "コピーするコメントがありません",
            "没有可复制的评论",
        ],
        "Comments copied without code" => [
            "코드를 제외하고 의견을 복사했습니다",
            "コードを除いてコメントをコピーしました",
            "已复制评论，不含代码",
        ],
        "Comments changed. Prepare the draft again." => [
            "의견이 변경됐습니다. 초안을 다시 만드세요.",
            "コメントが変更されました。下書きを作り直してください。",
            "评论已更改，请重新生成草稿。",
        ],
        "Draft PR into this branch" => [
            "이 브랜치 대상 PR 초안",
            "このブランチ向けの PR 下書き",
            "起草合入此分支的 PR",
        ],
        "Draft commit message" => [
            "커밋 메시지 초안",
            "コミットメッセージの下書き",
            "起草提交消息",
        ],
        "Review lines" => ["변경 줄 검토", "変更行を確認", "审查更改行"],
        "Line comment" => ["줄 의견", "行コメント", "行评论"],
        "Discard comments before changing Git views" => [
            "Git 화면을 바꾸려면 먼저 의견을 삭제하세요",
            "Git 表示を変更する前にコメントを破棄してください",
            "请先丢弃评论再切换 Git 视图",
        ],
        "Discard comments" => ["의견 삭제", "コメントを破棄", "丢弃评论"],
        "Only commented lines go into the AI draft" => [
            "의견을 남긴 줄만 AI 초안에 포함됩니다",
            "コメントした行だけを AI 下書きに含めます",
            "仅将有评论的行加入 AI 草稿",
        ],
        "Review the Git snapshot and provider before sending" => [
            "전송 전 Git 스냅샷과 AI 제공자를 확인하세요",
            "送信前に Git スナップショットとプロバイダーを確認",
            "发送前检查 Git 快照和提供商",
        ],
        "Review hunk commit" => ["부분 커밋 검토", "部分コミットを確認", "检查部分提交"],
        "Review issue metadata edit" => [
            "이슈 메타데이터 수정 검토",
            "Issue のメタデータ編集を確認",
            "检查议题元数据编辑",
        ],
        "Review VS Code location" => [
            "VS Code 위치 검토",
            "VS Code の位置を確認",
            "检查 VS Code 位置",
        ],
        "Include diagnostics" => ["진단 포함", "診断を含める", "包含诊断"],
        "Exclude diagnostics" => ["진단 제외", "診断を除外", "排除诊断"],
        "Open in VS Code" => ["VS Code에서 열기", "VS Code で開く", "在 VS Code 中打开"],
        "Open stopped source" => [
            "정지한 소스 열기",
            "停止位置のソースを開く",
            "打开暂停位置源码",
        ],
        "Review launch" => ["실행 검토", "起動を確認", "检查启动"],
        "Review load" => ["불러오기 검토", "読み込みを確認", "检查加载"],
        "Review local data format" => [
            "로컬 데이터 형식 검토",
            "ローカルデータ形式を確認",
            "检查本地数据格式",
        ],
        "Review merge" => ["병합 검토", "マージを確認", "检查合并"],
        "Review merge commit" => ["병합 커밋 검토", "マージコミットを確認", "检查合并提交"],
        "Review new execution" => ["새 실행 검토", "新しい実行を確認", "检查新执行"],
        "Review new external execution" => [
            "새 외부 실행 검토",
            "新しい外部実行を確認",
            "检查新的外部执行",
        ],
        "Review role approval" => [
            "역할 승인 요청 검토",
            "担当者の承認要求を確認",
            "检查角色审批请求",
        ],
        "Review pending Codex approval" => [
            "대기 중인 Codex 승인 검토",
            "保留中の Codex 承認を確認",
            "检查待处理的 Codex 批准",
        ],
        "Review rebase" => ["리베이스 검토", "リベースを確認", "检查变基"],
        "Review rebase merge" => ["리베이스 병합 검토", "リベースマージを確認", "检查变基合并"],
        "Review request" => ["요청 검토", "要求を確認", "检查请求"],
        "Review rerun" => ["재실행 검토", "再実行を確認", "检查重新运行"],
        "Review squash merge" => ["스쿼시 병합 검토", "スカッシュマージを確認", "检查压缩合并"],
        "Review tested merge" => [
            "테스트한 병합 검토",
            "テスト済みのマージを確認",
            "检查已测试的合并",
        ],
        "Run reviewed operation" => ["검토한 작업 실행", "確認した操作を実行", "运行已检查的操作"],
        "Run staged test" => [
            "Stage된 테스트 실행",
            "ステージ済みテストを実行",
            "运行已暂存的测试",
        ],
        "Run test in temporary Worktree" => [
            "임시 Worktree에서 테스트",
            "一時 Worktree でテスト",
            "在临时工作树中测试",
        ],
        "Save chunk" => ["부분 저장", "部分を保存", "保存片段"],
        "Save clone parent for account" => [
            "계정의 복제 상위 폴더 저장",
            "アカウントの複製先フォルダーを保存",
            "保存账户克隆父目录",
        ],
        "Save limits" => ["한도 저장", "上限を保存", "保存限额"],
        "Save local note" => ["로컬 메모 저장", "ローカルメモを保存", "保存本地笔记"],
        "Save node" => ["노드 저장", "ノードを保存", "保存节点"],
        "Save profile" => ["프로필 저장", "プロフィールを保存", "保存配置"],
        "Save repo list locally" => [
            "저장소 목록 로컬 저장",
            "リポジトリ一覧をローカル保存",
            "在本地保存仓库列表",
        ],
        "Save right" => ["오른쪽 저장", "右側を保存", "保存右侧"],
        "Save template" => ["템플릿 저장", "テンプレートを保存", "保存模板"],
        "Scope checks" => ["범위별 검사", "範囲別の検査", "范围检查"],
        "Search index" => ["검색 인덱스", "検索インデックス", "搜索索引"],
        "Search library" => ["라이브러리 검색", "ライブラリーを検索", "搜索库"],
        "Search local catalog" => ["로컬 목록 검색", "ローカルカタログを検索", "搜索本地目录"],
        "Search GitHub catalog" => [
            "GitHub 목록 검색",
            "GitHub カタログを検索",
            "搜索 GitHub 目录",
        ],
        "Search notes" => ["메모 검색", "メモを検索", "搜索笔记"],
        "Search project" => ["프로젝트 검색", "プロジェクトを検索", "搜索项目"],
        "Search titles" => ["제목 검색", "タイトルを検索", "搜索标题"],
        "Select" => ["선택", "選択", "选择"],
        "Select version / rollback" => [
            "버전 선택 / 되돌리기",
            "バージョン選択・ロールバック",
            "选择版本或回滚",
        ],
        "Send selection" => ["선택 내용 보내기", "選択内容を送信", "发送所选内容"],
        "Single expert" => ["전문가 한 명", "専門家一人", "单个专家"],
        "Size" => ["용량", "容量", "大小"],
        "Split right" => ["오른쪽 분할", "右側に分割", "向右拆分"],
        "Start reviewed chain" => [
            "검토한 순서로 시작",
            "確認した順序で起動",
            "按已检查的顺序启动",
        ],
        "Stop service" => ["서비스 중단", "サービスを停止", "停止服务"],
        "Submit reviewed action" => ["검토한 동작 실행", "確認した操作を実行", "提交已检查的操作"],
        "Suggest + reserve" => ["추천 후 예약", "候補を提案して予約", "建议并预留"],
        "Test ordered tree" => ["순서별 트리 테스트", "順序付きツリーをテスト", "测试按序树"],
        "Trust & complete" => ["신뢰 후 완료", "信頼して完了", "信任并完成"],
        "Trust & find definition" => ["신뢰 후 정의 찾기", "信頼して定義を検索", "信任并查找定义"],
        "Trust & find references" => ["신뢰 후 참조 찾기", "信頼して参照を検索", "信任并查找引用"],
        "Trust & preview rename" => [
            "신뢰 후 이름 변경 미리보기",
            "信頼して名前変更をプレビュー",
            "信任并预览重命名",
        ],
        "Trust & run Tree-sitter" => [
            "신뢰 후 Tree-sitter 실행",
            "信頼して Tree-sitter を実行",
            "信任并运行 Tree-sitter",
        ],
        "Trust & start in background" => [
            "신뢰 후 백그라운드 시작",
            "信頼してバックグラウンド起動",
            "信任并在后台启动",
        ],
        "Undo last edit" => ["마지막 편집 취소", "直前の編集を取り消す", "撤销上次编辑"],
        "Unsplit" => ["분할 해제", "分割を解除", "取消拆分"],
        "Update local index" => [
            "로컬 인덱스 갱신",
            "ローカルインデックスを更新",
            "更新本地索引",
        ],
        "Use" => ["사용", "使用", "使用"],
        "Use in Services" => ["서비스에서 사용", "サービスで使用", "在服务中使用"],
        "Choose app archive" => [
            "앱 압축 파일 선택",
            "アプリのアーカイブを選択",
            "选择应用压缩包",
        ],
        "Choose saved version" => [
            "이전 버전 폴더 선택",
            "保存済みバージョンを選択",
            "选择已保存版本",
        ],
        "Checking selected package…" => ["선택한 파일 확인 중…", "確認中…", "正在检查…"],
        "Applying reviewed change…" => ["확인한 변경 적용 중…", "変更を適用中…", "正在应用更改…"],
        "Installed files" => ["설치 위치", "インストール先", "安装位置"],
        "Previous version" => ["이전 버전", "以前のバージョン", "先前版本"],
        "Could not apply this change" => [
            "변경을 적용하지 못했습니다",
            "変更を適用できませんでした",
            "无法应用更改",
        ],
        "Restore saved version" => ["이전 버전 복구", "以前のバージョンに戻す", "恢复先前版本"],
        "Install local preview" => [
            "로컬 프리뷰 설치",
            "ローカルプレビューをインストール",
            "安装本地预览版",
        ],
        "Receipt SHA-256" => [
            "설치 기록 SHA-256",
            "インストール記録 SHA-256",
            "安装记录 SHA-256",
        ],
        "Archive SHA-256" => ["압축 파일 SHA-256", "アーカイブ SHA-256", "压缩包 SHA-256"],
        "Close installed copies and services. The previous version will be saved." => [
            "설치된 앱과 서비스를 종료하세요. 이전 버전은 보관됩니다.",
            "インストール済みのアプリとサービスを終了してください。旧版は保存されます。",
            "请关闭已安装的应用和服务。将保存旧版本。",
        ],
        "Confirm installation" => ["설치 확정", "インストールを確定", "确认安装"],
        "Keep the matching .sha256 file beside your archive. Installation does not start the app." => {
            [
                "압축 파일과 .sha256 파일을 같은 폴더에 두세요. 설치 후 앱은 자동 실행되지 않습니다.",
                "アーカイブと .sha256 を同じフォルダーに置いてください。自動起動はしません。",
                "将压缩包和 .sha256 放在同一文件夹。安装后不会自动启动。",
            ]
        }
        "Settings checkpoint" => ["설정 백업", "設定のバックアップ", "设置备份"],
        "Not included" => ["백업 제외", "対象外", "不包含"],
        "Apply without backup" => ["백업 없이 적용", "バックアップせずに適用", "不备份直接应用"],
        "Back up and apply" => ["백업 후 적용", "バックアップして適用", "备份并应用"],
        "No settings files to back up." => [
            "백업할 설정 파일이 없습니다.",
            "バックアップ対象の設定ファイルはありません。",
            "没有需要备份的设置文件。",
        ],
        "Saved versions" => ["이전 버전 목록", "保存済みバージョン", "已保存版本"],
        "Review version" => ["버전 검토", "バージョンを確認", "检查版本"],
        "No saved versions found." => [
            "보관된 버전이 없습니다.",
            "保存済みバージョンはありません。",
            "未找到已保存版本。",
        ],
        "Choose a copy to verify before restoring." => [
            "복구할 버전을 고르면 설치 파일을 검증합니다.",
            "復元するバージョンを選ぶとファイルを検証します。",
            "选择要恢复的版本以验证文件。",
        ],
        "Verify archive" => ["아카이브 검증", "アーカイブを検証", "验证归档"],
        "Wait ready" => ["준비 완료 대기", "準備完了を待つ", "等待就绪"],
        "Clear backup base" => ["기준 백업 해제", "基準を解除", "清除基准备份"],
        "Use as backup base" => [
            "기준 백업으로 선택",
            "基準バックアップに設定",
            "设为基准备份",
        ],
        "Export private history" => [
            "개인 기록 내보내기",
            "非公開の履歴を書き出す",
            "导出私人历史记录",
        ],
        "Restore reviewed history" => [
            "검토한 기록 복원",
            "確認した履歴を復元",
            "恢复已检查的历史记录",
        ],
        "Review history archive" => ["기록 아카이브 검토", "履歴アーカイブを確認", "检查历史归档"],
        "New tool window" => ["새 도구 창", "新しいツールウィンドウ", "新工具窗口"],
        "Preset A" => ["프리셋 A", "プリセット A", "预设 A"],
        "Preset B" => ["프리셋 B", "プリセット B", "预设 B"],
        "Preset C" => ["프리셋 C", "プリセット C", "预设 C"],
        "Save layout" => ["배치 저장", "レイアウトを保存", "保存布局"],
        "Open layout" => ["배치 열기", "レイアウトを開く", "打开布局"],
        "Review outcomes" => ["결과 확인", "結果を確認", "核实结果"],
        "Review steps" => ["단계 검토", "ステップを確認", "检查步骤"],
        "Appearance" => ["모양", "外観", "外观"],
        "Apply theme" => ["테마 적용", "テーマを適用", "应用主题"],
        "Review theme" => ["테마 검토", "テーマを確認", "检查主题"],
        "Copy active theme" => ["현재 테마 복사", "現在のテーマをコピー", "复制当前主题"],
        "Default draft" => ["기본 테마 초안", "既定の下書き", "默认草稿"],
        "Discard theme draft" => ["테마 초안 버리기", "テーマの下書きを破棄", "放弃主题草稿"],
        "All activity" => ["전체 활동", "すべての活動", "所有活动"],
        "Prepare Compose" => ["Compose 준비", "Compose を準備", "准备 Compose"],
        "Prepare SQLite" => ["SQLite 준비", "SQLite を準備", "准备 SQLite"],
        "Prepare process" => ["프로세스 준비", "プロセスを準備", "准备进程"],
        "Publish reviewed to local bare Git" => [
            "검토한 내용을 로컬 Bare 저장소에 반영",
            "確認した変更をローカルのベアリポジトリに反映",
            "将已检查的更改写入本地裸仓库",
        ],
        "Review local Git exchange" => [
            "로컬 Git 교환 검토",
            "ローカル Git の交換を確認",
            "检查本地 Git 交换",
        ],
        "Set model" => ["모델 설정", "モデルを設定", "设置模型"],
        "Compare matches" => ["검색 결과 비교", "一致項目を比較", "比较匹配项"],
        "Semantic search" => ["의미 검색", "意味検索", "语义搜索"],
        "Clear search" => ["검색 비우기", "検索を消去", "清空搜索"],
        "Review local search" => ["로컬 검색 검토", "ローカル検索を確認", "检查本地搜索"],
        "Send to local Ollama" => [
            "로컬 Ollama로 전송",
            "ローカル Ollama に送信",
            "发送到本地 Ollama",
        ],
        "Open result" => ["결과 열기", "結果を開く", "打开结果"],
        "Finish or cancel the command draft before sending" => [
            "초안 작성을 마치거나 취소한 뒤 전송하세요",
            "下書きを完了またはキャンセルしてから送信してください",
            "请先完成或取消命令草稿再发送",
        ],
        "Use one short line to describe a command" => [
            "명령을 짧은 한 줄로 설명하세요",
            "コマンドを短い 1 行で説明してください",
            "请用简短的一行描述命令",
        ],
        "Use Workflows for parallel actions" => [
            "병렬 실행은 워크플로우를 사용하세요",
            "並列実行にはワークフローを使用してください",
            "请使用工作流并行执行",
        ],
        "No matching command. Check the project and try rust test or npm test." => [
            "일치하는 명령이 없습니다. 프로젝트를 확인하고 rust test 또는 npm test를 시도하세요.",
            "該当するコマンドがありません。プロジェクトを確認し、rust test または npm test を試してください。",
            "没有匹配的命令。请检查项目并尝试 rust test 或 npm test。",
        ],
        "Describe a command" => ["명령 설명", "コマンドを説明", "描述命令"],
        "Draft command" => ["명령 초안 만들기", "コマンド案を作成", "生成命令草稿"],
        "Clear the command line before drafting" => [
            "기존 명령을 먼저 비워 주세요",
            "先にコマンド行を空にしてください",
            "请先清空命令行",
        ],
        "Draft only · check the shell directory and command before sending" => [
            "초안만 작성됨 · 전송 전 현재 폴더와 명령을 확인하세요",
            "下書きのみ · 送信前に作業場所とコマンドを確認",
            "仅生成草稿 · 发送前请检查目录和命令",
        ],
        "Local only · try git status or Rust check then run tests" => [
            "로컬 처리 · 예시  깃 상태 / Rust 검사 후 테스트",
            "ローカル処理 · 例  git status / Rust check then run tests",
            "仅本地处理 · 示例  git status / Rust check then run tests",
        ],
        "Clear reviewed command" => [
            "검토한 명령 지우기",
            "確認したコマンドを消去",
            "清除已检查的命令",
        ],
        "Review CI failure" => ["CI 실패 검토", "CI の失敗を確認", "检查 CI 失败"],
        "Prepare CI draft" => ["CI 분석 초안 작성", "CI 分析の下書き", "准备 CI 分析草稿"],
        "Clear issue draft" => ["이슈 초안 지우기", "課題の下書きを消去", "清空议题草稿"],
        "Editor tools" => ["편집 도구", "編集ツール", "编辑工具"],
        "@ recent projects" => ["@ 최근 프로젝트", "@ 最近のプロジェクト", "@ 最近的项目"],
        "Dock beside editor" => ["편집기 옆에 고정", "エディタの横に固定", "固定到编辑器旁"],
        "Expand panel" => ["패널 확대", "パネルを拡大", "展开面板"],
        "Unpin panel" => ["고정 해제", "固定を解除", "取消固定"],
        "Copy full answer" => ["답변 전체 복사", "回答全体をコピー", "复制完整回复"],
        "Answer copied" => ["답변을 복사했습니다", "回答をコピーしました", "回复已复制"],
        "Previous page" => ["이전 페이지", "前のページ", "上一页"],
        "Next page" => ["다음 페이지", "次のページ", "下一页"],
        "Load more repositories" => [
            "저장소 더 불러오기",
            "リポジトリをさらに読み込む",
            "加载更多仓库",
        ],
        "Copy version" => ["버전 복사", "バージョンをコピー", "复制版本"],
        "Preview clipboard" => ["클립보드 미리보기", "クリップボードを確認", "预览剪贴板"],
        "Stop recording" => ["시연 기록 중지", "記録を停止", "停止记录"],
        "Start recording" => ["시연 기록 시작", "記録を開始", "开始记录"],
        "Resume recording" => ["시연 기록 재개", "記録を再開", "继续记录"],
        "Preview workflow" => ["워크플로 미리보기", "ワークフローを確認", "预览工作流"],
        "Discard recording" => ["시연 기록 버리기", "記録を破棄", "丢弃记录"],
        "Review recorded tool" => [
            "기록한 도구 검토",
            "記録したツールを確認",
            "检查已记录的工具",
        ],
        "External tools" => ["외부 도구", "外部ツール", "外部工具"],
        "Recording" => ["기록 중", "記録中", "记录中"],
        "Stopped" => ["기록 중지됨", "記録停止", "已停止"],
        "steps" => ["단계", "ステップ", "步"],
        "Installed" => ["설치됨", "インストール済み", "已安装"],
        "Unavailable" => ["사용 불가", "利用不可", "不可用"],
        "Register executable" => ["실행 파일 등록", "実行ファイルを登録", "注册可执行文件"],
        "Name" => ["이름", "名前", "名称"],
        "Absolute executable path" => [
            "실행 파일 절대 경로",
            "実行ファイルの絶対パス",
            "可执行文件绝对路径",
        ],
        "Static checks passed. Nothing ran. Verify the publisher before launch." => [
            "설정 검사를 통과했습니다. 실행된 프로그램은 없습니다. 실행 전 배포자를 확인하세요.",
            "設定の確認に合格しました。未実行です。起動前に配布元を確認してください。",
            "配置检查通过，未启动程序。启动前请核实发布者。",
        ],
        "MCP check blocked" => [
            "MCP 설정 점검 차단",
            "MCP 設定の確認をブロック",
            "MCP 检查已阻止",
        ],
        "Compare two PNGs" => ["PNG 두 장 비교", "PNG 2 枚を比較", "比较两张 PNG"],
        "Select exactly two PNGs in this project" => [
            "현재 프로젝트 안에서 PNG 두 장을 선택하세요.",
            "このプロジェクトの PNG を 2 枚選択してください。",
            "请选择当前项目中的两张 PNG。",
        ],
        "Review both PNGs. Craft Anything will receive temporary copies." => [
            "두 PNG를 확인하세요. Craft Anything에 임시 사본을 전달합니다.",
            "PNG を確認してください。Craft Anything に一時コピーを渡します。",
            "请确认两张 PNG。将向 Craft Anything 提供临时副本。",
        ],
        "Cancelled. No program was started." => [
            "취소했습니다. 프로그램은 실행되지 않았습니다.",
            "キャンセルしました。プログラムは起動していません。",
            "已取消，未启动程序。",
        ],
        "Choose executable" => ["실행 파일 선택", "実行ファイルを選択", "选择可执行文件"],
        "Optional arguments · one per line or a JSON array" => [
            "실행 옵션은 선택 사항입니다. 한 줄에 하나씩 또는 JSON 배열로 입력하세요.",
            "引数は任意です。1 行に 1 つ、または JSON 配列で入力してください。",
            "参数可选，每行一个或使用 JSON 数组。",
        ],
        "Use one argument per line or a JSON array of strings." => [
            "한 줄에 하나씩 입력하거나 JSON 문자열 배열을 사용하세요.",
            "1 行に 1 つ、または文字列の JSON 配列を入力してください。",
            "请每行输入一个参数，或使用 JSON 字符串数组。",
        ],
        "Local extension catalog" => ["로컬 확장 목록", "ローカル拡張一覧", "本地扩展目录"],
        "GitHub extension catalog" => {
            ["GitHub 확장 목록", "GitHub 拡張カタログ", "GitHub 扩展目录"]
        }
        "Trusted owner/repository · explicit search only" => [
            "신뢰하는 소유자/저장소 · 명시적 검색만",
            "信頼する所有者/リポジトリ · 明示的な検索のみ",
            "可信所有者/仓库 · 仅手动搜索",
        ],
        "Local JSON manifests · no network or automatic install" => [
            "로컬 JSON만 조회합니다. 네트워크 연결이나 자동 설치는 없습니다.",
            "ローカル JSON のみ。ネット接続や自動インストールは行いません。",
            "仅读取本地 JSON，不联网或自动安装。",
        ],
        "Catalog folder" => ["목록 폴더", "一覧フォルダ", "目录文件夹"],
        "Search by name, publisher or version" => [
            "이름·게시자·버전으로 검색",
            "名前・発行者・バージョンで検索",
            "按名称、发布者或版本搜索",
        ],
        "Adapter manifest" => ["어댑터 선언 파일", "アダプターマニフェスト", "适配器清单"],
        "Absolute JSON file path for import or new export" => [
            "가져오거나 내보낼 JSON 파일의 절대 경로",
            "入出力先 JSON ファイルの絶対パス",
            "导入或导出的 JSON 文件绝对路径",
        ],
        "Confirm external process" => [
            "외부 프로세스 실행 확인",
            "外部プロセスの実行を確認",
            "确认运行外部进程",
        ],
        "Only successful built-in actions are recorded. Paths, input, output, screen and custom commands are excluded. Each step needs confirmation." => {
            [
                "성공한 내장 도구 요청만 기록합니다. 경로·입력·출력·화면·사용자 명령은 제외하며 각 단계를 직접 확인합니다.",
                "成功した組み込み操作だけを記録します。パス、入出力、画面、独自コマンドは除外し、各手順に確認が必要です。",
                "仅记录成功的内置操作。不记录路径、输入输出、屏幕或自定义命令。每步都需要确认。",
            ]
        }
        "Preview capabilities" => ["지원 기능 조회 미리보기", "機能照会を確認", "预览功能查询"],
        "Preview MCP discovery" => [
            "MCP 목록 조회 미리보기",
            "MCP 一覧の確認",
            "预览 MCP 列表查询",
        ],
        "Tool changed. Preview again." => [
            "도구가 변경됐습니다. 다시 검토하세요.",
            "ツールが変更されました。再確認してください。",
            "工具已更改，请重新预览。",
        ],
        "Legacy MCP registration · review the digest before discovery" => [
            "이전 MCP 등록 · 탐색 전에 MCP 해시를 검토하세요",
            "以前の MCP 登録 · 検出前にハッシュを確認してください",
            "旧版 MCP 注册 · 发现工具前请检查哈希",
        ],
        "Project MCP · unsigned · digest checked on preview" => [
            "프로젝트 MCP · 미서명 · 미리보기 시 해시 대조",
            "プロジェクト MCP · 未署名 · プレビュー時にハッシュ確認",
            "项目 MCP · 未签名 · 预览时检查哈希",
        ],
        "Review MCP digest" => ["MCP 해시 검토", "MCP ハッシュを確認", "检查 MCP 哈希"],
        "Confirm new digest" => ["새 해시 적용", "新しいハッシュを承認", "确认新哈希"],
        "Updates the saved digest for all projects. Verify the publisher first." => [
            "모든 프로젝트에 저장된 해시를 갱신합니다. 먼저 게시자를 확인하세요.",
            "全プロジェクトのハッシュを更新します。発行元を確認してください。",
            "更新所有项目的哈希。请先验证发布者。",
        ],
        "Checking executable…" => [
            "실행 파일 확인 중…",
            "実行ファイルを確認中…",
            "正在检查可执行文件…",
        ],
        "Check MCP settings" => ["MCP 설정 점검", "MCP 設定を確認", "检查 MCP 设置"],
        "Local stdio MCP · check before registration, then select the server and preview discovery. Servers run with your OS permissions." => {
            [
                "로컬 stdio MCP · 설정 점검 후 등록하고 서버를 선택해 목록 조회를 검토하세요. 서버는 사용자 권한으로 실행됩니다.",
                "ローカル stdio MCP · 設定確認後に登録し、サーバーを選んで一覧照会を確認してください。ユーザー権限で動作します。",
                "本地 stdio MCP · 先检查再注册，然后选择服务器并预览查询。服务器使用当前用户权限。",
            ]
        }
        "Checking local declarations…" => [
            "로컬 설정 점검 중…",
            "ローカル設定を確認中…",
            "正在检查本地设置…",
        ],
        "No custom entries found." => [
            "사용자 등록 항목이 없습니다.",
            "登録項目がありません。",
            "没有自定义项目。",
        ],
        "Local snapshot only. No server was launched." => [
            "현재 로컬 설정만 확인했습니다. 서버는 실행하지 않았습니다.",
            "ローカル設定のみ確認しました。サーバーは起動していません。",
            "仅检查了本地设置。未启动服务器。",
        ],
        "Register as general tool" => [
            "일반 실행 도구로 등록",
            "通常のツールとして登録",
            "注册为普通工具",
        ],
        "Local MCP · discovery only · digest checked on preview" => [
            "로컬 MCP · 목록 조회 전용 · 검토 시 해시 확인",
            "ローカル MCP · 一覧取得のみ · ハッシュ確認あり",
            "本地 MCP · 仅发现工具 · 预览时检查哈希",
        ],
        "Review MCP registration" => ["MCP 등록 검토", "MCP 登録を確認", "检查 MCP 注册"],
        "Confirm MCP registration" => ["MCP 등록 확정", "MCP 登録を確定", "确认 MCP 注册"],
        "Review the executable and arguments before registering. Nothing will run." => [
            "등록 전 실행 파일과 인자를 확인하세요. 실행되지는 않습니다.",
            "登録前に実行ファイルと引数を確認してください。起動はしません。",
            "注册前请确认可执行文件和参数。不会运行程序。",
        ],
        "This adds one tool to your local Kitweft settings for all projects. Publisher not verified." => {
            [
                "모든 프로젝트에 적용되는 로컬 Kitweft 설정에 도구 하나를 추가합니다. 배포자는 확인되지 않았습니다.",
                "全プロジェクト共通のローカル設定に追加します。発行元は未確認です。",
                "将工具添加到所有项目共用的本地设置。发布者未验证。",
            ]
        }
        "Registered locally. Review MCP discovery separately." => [
            "로컬 등록 완료. MCP 기능 조회는 별도 검토가 필요합니다.",
            "ローカルに登録しました。MCP 機能の確認は別途行ってください。",
            "已在本地注册。请单独检查 MCP 功能发现。",
        ],
        "Manual review required. Unsupported settings will not be copied." => [
            "수동 검토가 필요합니다. 지원하지 않는 설정은 복사하지 않습니다.",
            "手動確認が必要です。未対応の設定はコピーされません。",
            "需手动检查。不会复制不支持的设置。",
        ],
        "Audit MCP settings" => ["MCP 일괄 점검", "MCP 一括確認", "批量检查 MCP"],
        "Hide report" => ["보고서 숨기기", "結果を隠す", "隐藏报告"],
        "Basic checks passed. Publisher and runtime behavior not verified." => [
            "기본 검사 통과. 게시자와 실행 동작은 미확인입니다.",
            "基本確認済み。発行元と動作は未確認です。",
            "基本检查通过。发布者及运行行为未验证。",
        ],
        "Declaration only. Verify the executable and publisher before trusting it." => [
            "선언만 확인했습니다. 실행 파일과 게시자를 확인하세요.",
            "宣言のみ確認。実行ファイルと発行元を確認してください。",
            "仅检查了声明。请核实执行文件和发布者。",
        ],
        "Expected a small regular JSON file with at most 128 MCP servers." => [
            "일반 JSON 파일과 서버 128개 이하가 필요합니다.",
            "通常の JSON ファイルと最大128件のサーバーが必要です。",
            "需要普通 JSON 文件，最多 128 个服务器。",
        ],
        "Missing or invalid server command." => [
            "서버 명령이 없거나 잘못됐습니다.",
            "サーバーコマンドがないか無効です。",
            "服务器命令缺失或无效。",
        ],
        "Remote or unsupported transport. Verify the destination separately." => [
            "원격 또는 미지원 연결입니다. 대상을 별도로 확인하세요.",
            "リモートまたは非対応の通信です。接続先を確認してください。",
            "远程或不支持的传输方式。请核实目标。",
        ],
        "Review arguments for credentials, substitutions and script execution." => [
            "인자의 인증값·치환·스크립트 실행 여부를 검토하세요.",
            "引数の認証情報、置換、スクリプト実行を確認してください。",
            "检查参数中的凭据、替换和脚本执行。",
        ],
        "Review environment and headers. Keep secrets out of version control." => [
            "환경변수와 헤더를 확인하고 비밀값은 버전 관리에서 제외하세요.",
            "環境変数とヘッダーを確認し、秘密情報を管理対象から外してください。",
            "检查环境变量和请求头，避免将密钥提交到版本库。",
        ],
        "Review executable location, availability, permissions and launcher type." => [
            "실행 파일 위치·설치·권한·실행기 종류를 확인하세요.",
            "実行ファイルの場所、権限と種類を確認してください。",
            "检查执行文件位置、可用性、权限和启动器。",
        ],
        "Review shell or package runner. Prefer an installed server." => [
            "셸이나 패키지 실행기 대신 설치된 서버를 지정하세요.",
            "シェルやパッケージランナーを避け、インストール済みサーバーを指定してください。",
            "请指定已安装的服务器，避免使用 shell 或包运行器。",
        ],
        "Settings unreadable. Inspect the local file before continuing." => [
            "설정을 읽을 수 없습니다. 로컬 파일을 확인하세요.",
            "設定が読めません。ローカルファイルを確認してください。",
            "无法读取设置。请检查本地文件。",
        ],
        "Use an absolute executable outside the project." => [
            "프로젝트 외부 실행 파일의 절대 경로를 사용하세요.",
            "プロジェクト外の実行ファイルを絶対パスで指定してください。",
            "使用项目外的可执行文件绝对路径。",
        ],
        "Use fixed MCP arguments without secrets, URLs or substitution." => [
            "비밀값·URL·치환이 없는 고정 인자를 사용하세요.",
            "秘密情報、URL、置換のない固定引数を使用してください。",
            "使用不含密钥、URL 和替换的固定参数。",
        ],
        "REA discovery only. No analysis target or credentials are sent." => [
            "REA 목록만 조회합니다. 분석 대상이나 인증정보를 보내지 않습니다.",
            "REA 一覧だけを照会します。解析対象や認証情報は送信しません。",
            "仅查询 REA 列表，不发送分析目标或凭据。",
        ],
        "Check local advisories" => ["로컬 권고 대조", "ローカル勧告と照合", "检查本地公告"],
        "Offline npm, Rust and Python advisory check · absolute OSV JSON file path" => [
            "오프라인 npm·Rust·Python 점검 · OSV JSON 파일 절대 경로",
            "オフライン npm・Rust・Python 照合 · OSV JSON の絶対パス",
            "离线 npm、Rust 和 Python 检查 · OSV JSON 文件绝对路径",
        ],
        "Local snapshot only. Coverage depends on the advisory file." => [
            "대조 시점의 결과입니다. 선택한 권고 파일 범위만 확인합니다.",
            "選択した勧告ファイルに限定した照合時点の結果です。",
            "仅为本次检查的结果，覆盖范围取决于所选公告文件。",
        ],
        "Affected version" => ["영향받는 버전", "影響を受けるバージョン", "受影响版本"],
        "Review version range" => [
            "버전 범위 확인 필요",
            "バージョン範囲を要確認",
            "需核实版本范围",
        ],
        "Choose OSV file" => ["OSV 파일 선택", "OSV ファイルを選択", "选择 OSV 文件"],
        "+ Send" => ["+ 전송", "+ 送信", "+ 发送"],
        "Abort" => ["중단", "中止", "中止"],
        "Absolute JSON archive path · export creates a new file · review before additive restore" => {
            [
                "JSON 압축 파일의 절대 경로 · 내보내기는 새 파일 생성 · 추가 복원 전 검토",
                "JSON アーカイブの絶対パス · エクスポートは新規ファイルを作成 · 追加復元の前に確認",
                "JSON 压缩包的绝对路径 · 导出会新建文件 · 追加恢复前请先检查",
            ]
        }
        "Absolute path for a project-scoped selection file" => [
            "프로젝트 선택 파일의 절대 경로",
            "プロジェクト選択ファイルの絶対パス",
            "项目选择文件的绝对路径",
        ],
        "Absolute shared folder" => [
            "공유 폴더 절대 경로",
            "共有フォルダーの絶対パス",
            "共享文件夹的绝对路径",
        ],
        "Two open PR numbers · 12 34" => [
            "열린 PR 번호 두 개 · 12 34",
            "オープン PR 番号 2 件 · 12 34",
            "两个开放的 PR 编号 · 12 34",
        ],
        "Comparing PR files…" => [
            "PR 파일 비교 중…",
            "PR ファイルを比較中…",
            "正在比较 PR 文件…",
        ],
        "Compare PR files" => ["PR 파일 비교", "PR ファイルを比較", "比较 PR 文件"],
        "Enter two different PR numbers" => [
            "서로 다른 PR 번호 두 개를 입력하세요",
            "異なる PR 番号を 2 件入力してください",
            "请输入两个不同的 PR 编号",
        ],
        "Actions run ID or PR number" => [
            "Actions 실행 ID 또는 PR 번호",
            "Actions 実行 ID または PR 番号",
            "Actions 运行 ID 或 PR 编号",
        ],
        "After" => ["이후", "後", "之后"],
        "Answers appear here after an explicit request. Check Usage for recent Claude Code limit reports." => {
            [
                "명시적으로 요청하면 답변이 표시됩니다. 최근 Claude Code 한도 보고는 사용량에서 확인하세요.",
                "明示的に依頼すると回答が表示されます。Claude Code の最新の上限報告は使用量で確認できます。",
                "明确请求后会在此显示答案。请在用量中查看最近的 Claude Code 额度报告。",
            ]
        }
        "Apply reviewed issue edit" => [
            "검토한 이슈 수정 적용",
            "確認した変更を適用",
            "应用已检查的议题更改",
        ],
        "Apply stash" => ["스태시 적용", "スタッシュを適用", "应用贮藏"],
        "Approval required · an approved command may leave the sandbox" => [
            "승인이 필요합니다 · 승인된 명령은 샌드박스 밖에서 실행될 수 있습니다",
            "承認が必要です · 承認したコマンドはサンドボックス外で実行される場合があります",
            "需要批准 · 已批准的命令可能在沙箱外运行",
        ],
        "Archive" => ["보관", "アーカイブ", "归档"],
        "Ask reads · Edit allows workspace writes" => [
            "Ask는 읽기 전용 · Edit는 작업 공간 쓰기 허용",
            "Ask は読み取り専用 · Edit はワークスペースへの書き込みを許可",
            "Ask 仅可读取 · Edit 允许写入工作区",
        ],
        "Assignment" => ["할당", "割り当て", "分配"],
        "Avatar label" => ["아바타 이름", "アバター名", "头像名称"],
        "Background services survive app exit. Output is discarded. Idle time counts silence, including quiet work." => {
            [
                "백그라운드 서비스는 앱을 종료해도 실행됩니다. 출력은 저장하지 않습니다. 작업 중 출력이 없어도 유휴 시간으로 계산됩니다.",
                "バックグラウンドサービスはアプリ終了後も動作します。出力は保存されません。出力のない作業時間もアイドル時間に含まれます。",
                "后台服务在应用退出后仍会运行。输出不会保存。即使任务仍在运行，没有输出的时间也会计为闲置。",
            ]
        }
        "Batch Clone · one GitHub URL per line · selected clone parent is used" => [
            "Clone 일괄 처리 · 줄마다 GitHub URL 하나 · 선택한 Clone 상위 폴더 사용",
            "Clone 一括処理 · 1 行に GitHub URL を 1 つ · 選択した Clone 親フォルダーを使用",
            "批量克隆 · 每行一个 GitHub URL · 使用已选克隆父目录",
        ],
        "Before" => ["이전", "前", "之前"],
        "Bind" => ["연결", "関連付け", "绑定"],
        "Body" => ["본문", "本文", "正文"],
        "Branch name" => ["브랜치 이름", "ブランチ名", "分支名称"],
        "Breakpoint before command" => [
            "명령 실행 전 중단점",
            "コマンド実行前のブレークポイント",
            "命令执行前的断点",
        ],
        "Cancel removal" => ["삭제 취소", "削除をキャンセル", "取消删除"],
        "Checks recorded estimates before new requests. Missing prices and in-flight charges are not included. Zero disables a limit." => {
            [
                "새 요청 전에 기록된 추정 비용을 확인합니다. 가격 정보가 없거나 진행 중인 요청의 비용은 포함되지 않습니다. 0은 한도 해제입니다.",
                "新しいリクエストの前に記録済みの推定費用を確認します。価格不明の費用と処理中の請求は含みません。0 は上限なしです。",
                "新请求前检查已记录的估算费用。不含缺少价格的数据和进行中请求的费用。0 表示不设限。",
            ]
        }
        "Choose a profile, bind stored references, then confirm each launch." => [
            "프로필을 선택하고 저장된 참조를 연결한 뒤 실행할 때마다 확인하세요.",
            "プロファイルを選び、保存済みの参照を設定してから、起動ごとに確認してください。",
            "选择配置，绑定已保存的引用，并在每次启动前确认。",
        ],
        "Clear assignees selected" => [
            "담당자 전체 해제 선택됨",
            "全担当者の解除を選択中",
            "已选择清空负责人",
        ],
        "Clear labels selected" => [
            "라벨 전체 삭제 선택됨",
            "全ラベルの解除を選択中",
            "已选择清空标签",
        ],
        "Clear milestone selected" => [
            "마일스톤 해제 선택됨",
            "マイルストーンの解除を選択中",
            "已选择移除里程碑",
        ],
        "Clear mission" => ["미션 초기화", "ミッションをクリア", "清空任务"],
        "Codex" => ["Codex", "Codex", "Codex"],
        "Command" => ["명령", "コマンド", "命令"],
        "Command or branch order changed. Review the inputs and test again." => [
            "명령이나 브랜치 순서가 바뀌었습니다. 입력 내용을 검토한 후 다시 테스트하세요.",
            "コマンドまたはブランチ順が変わりました。入力を確認して再テストしてください。",
            "命令或分支顺序已更改。请检查输入并重新测试。",
        ],
        "Commands use the reviewed template snapshot. Arm explicitly to watch for future changes." => {
            [
                "명령은 검토한 템플릿 사본을 사용합니다. 이후 변경을 감지하려면 명시적으로 감시를 활성화하세요.",
                "コマンドはレビュー済みテンプレートのスナップショットを使います。今後の変更を監視するには明示的に有効化してください。",
                "命令使用已审核的模板快照。要监视后续更改，请明确启用。",
            ]
        }
        "Commit author · repository and linked worktrees" => [
            "커밋 작성자 · 저장소 및 연결된 워크트리",
            "コミット作成者 · リポジトリと関連ワークツリー",
            "提交作者 · 仓库和关联的工作树",
        ],
        "Commit message · includes every staged path shown above" => [
            "커밋 메시지 · 위에 표시된 스테이지 경로 모두 포함",
            "コミットメッセージ · 上記のステージ済みパスをすべて含む",
            "提交信息 · 包含上方所有已暂存路径",
        ],
        "Commit message · includes only the reviewed hunk" => [
            "커밋 메시지 · 검토한 변경 블록만 포함",
            "コミットメッセージ · 確認した変更ブロックのみ",
            "提交信息 · 仅包含已检查的更改块",
        ],
        "Commit reviewed index" => [
            "검토한 인덱스 커밋",
            "確認したインデックスをコミット",
            "提交已检查的索引",
        ],
        "Commit selected hunk" => [
            "선택한 변경 블록 커밋",
            "選択した変更ブロックをコミット",
            "提交所选更改块",
        ],
        "Committed branches only · preview again before testing" => [
            "커밋된 브랜치만 · 테스트 전에 다시 미리보기",
            "コミット済みブランチのみ · テスト前に再プレビュー",
            "仅限已提交的分支 · 测试前请重新预览",
        ],
        "Compose file under selected worktree" => [
            "선택한 워크트리의 Compose 파일",
            "選択したワークツリー内の Compose ファイル",
            "所选工作树中的 Compose 文件",
        ],
        "Confirm Abort" => ["중단 확인", "中止を確定", "确认中止"],
        "Confirm apply" => ["적용 확인", "適用を確定", "确认应用"],
        "Confirm author" => ["작성자 저장 확인", "作成者の保存を確認", "确认保存作者"],
        "Confirm clear" => ["초기화 확인", "クリアを確定", "确认清空"],
        "Confirm clearing reviewed issue fields" => [
            "검토한 이슈 필드 삭제 확인",
            "確認した項目の消去を確定",
            "确认清空已检查的议题字段",
        ],
        "Confirm deactivate" => ["비활성화 확인", "無効化を確定", "确认停用"],
        "Confirm replace role" => ["역할 교체 확인", "役割の置換を確定", "确认替换角色"],
        "Create & switch" => ["생성 후 전환", "作成して切り替え", "创建并切换"],
        "Create Issue or PR · title" => [
            "Issue 또는 PR 만들기 · 제목",
            "Issue または PR を作成 · タイトル",
            "创建 Issue 或 PR · 标题",
        ],
        "Create a separate copy of this session?" => [
            "이 세션을 별도 복사본으로 만들까요?",
            "このセッションのコピーを別に作成しますか？",
            "要为此会话创建单独副本吗？",
        ],
        "Create checks out a new branch and may run Git hooks. Managed worktrees appear next to the main repository." => {
            [
                "Create는 새 브랜치를 체크아웃하며 Git 훅을 실행할 수 있습니다. 관리 중인 worktree는 기본 저장소 옆에 표시됩니다.",
                "Create は新しいブランチをチェックアウトし、Git フックを実行する場合があります。管理対象の worktree はメインリポジトリの隣に作られます。",
                "Create 会检出新分支，也可能运行 Git 钩子。受管理的 worktree 会创建在主仓库旁边。",
            ]
        }
        "Daily" => ["일간", "日次", "每日"],
        "Dependency commands" => ["依存関係コマンド", "依存関係コマンド", "依赖项命令"],
        "Describe an edit to the selection or an insertion at the cursor." => [
            "선택 영역의 수정 또는 커서 위치에 삽입할 내용을 설명하세요.",
            "選択範囲の編集またはカーソル位置への挿入内容を説明してください。",
            "请描述如何修改所选内容或在光标处插入内容。",
        ],
        "Describe the objective. A plan never starts a paid request by itself." => [
            "목표를 설명하세요. 계획 작성만으로 유료 요청이 시작되지는 않습니다.",
            "目的を入力してください。計画だけで有料リクエストが始まることはありません。",
            "请描述目标。仅制定计划不会发起付费请求。",
        ],
        "Edit issue · number, replacement labels (one per line), replacement assignee, milestone number · blank fields stay unchanged" => {
            [
                "이슈 편집 · 번호, 변경할 라벨(줄마다 하나), 변경할 담당자, 마일스톤 번호 · 빈 항목은 유지됩니다",
                "Issue を編集 · 番号、変更するラベル（1 行に 1 つ）、担当者、マイルストーン番号 · 空欄は変更しません",
                "编辑议题 · 编号、替换标签（每行一个）、替换负责人、里程碑编号 · 空白字段保持不变",
            ]
        }
        "Edit the theme or paste a shared JSON theme. These settings affect all local windows." => {
            [
                "테마를 편집하거나 공유 JSON 테마를 붙여 넣으세요. 설정은 모든 로컬 창에 적용됩니다.",
                "テーマを編集するか、共有 JSON テーマを貼り付けます。設定はすべてのローカルウィンドウに適用されます。",
                "编辑主题或粘贴共享的 JSON 主题。这些设置会应用于所有本地窗口。",
            ]
        }
        "Editor paths" => ["편집기 경로", "エディターのパス", "编辑器路径"],
        "Email" => ["이메일", "メールアドレス", "电子邮件"],
        "Embedding model already installed locally" => [
            "임베딩 모델이 로컬에 이미 설치되어 있습니다",
            "埋め込みモデルはローカルにインストール済みです",
            "嵌入模型已安装在本地",
        ],
        "Enter a name before choosing Team, Person or Task. Nothing is shared automatically." => [
            "팀·담당자·작업을 선택하기 전에 이름을 입력하세요. 자동으로 공유되지 않습니다.",
            "チーム・担当者・タスクを選ぶ前に名前を入力してください。自動では共有されません。",
            "选择团队、人员或任务前，请先输入名称。内容不会自动共享。",
        ],
        "Event IDs remain stable in this database. UTC seconds, source and outcome are shown without prompts." => {
            [
                "이 데이터베이스에서 이벤트 ID는 유지됩니다. 프롬프트는 저장하지 않고 UTC 초, 출처, 결과를 표시합니다.",
                "このデータベースではイベント ID を維持します。プロンプトは表示せず、UTC 秒、ソース、結果を示します。",
                "事件 ID 在此数据库中保持不变。显示 UTC 秒、来源和结果，不显示提示内容。",
            ]
        }
        "Exchange folder (absolute path)" => [
            "교환 폴더 (절대 경로)",
            "交換フォルダー（絶対パス）",
            "交换文件夹（绝对路径）",
        ],
        "Existing absolute bare Git folder" => [
            "기존 bare Git 폴더의 절대 경로",
            "既存の bare Git フォルダーの絶対パス",
            "现有 bare Git 文件夹的绝对路径",
        ],
        "Existing absolute download folder" => [
            "기존 다운로드 폴더의 절대 경로",
            "既存のダウンロードフォルダーの絶対パス",
            "现有下载文件夹的绝对路径",
        ],
        "Existing local branch or full commit ID" => [
            "기존 로컬 브랜치 또는 전체 커밋 ID",
            "既存のローカルブランチまたは完全なコミット ID",
            "现有本地分支或完整提交 ID",
        ],
        "Expertise" => ["전문 분야", "専門分野", "专长"],
        "External outcome records" => [
            "외부 작업 결과 기록",
            "外部操作の結果記録",
            "外部操作结果记录",
        ],
        "Find output" => ["출력에서 찾기", "出力を検索", "查找输出"],
        "For edits, choose a clean managed worktree in Worktrees and assign it to this role." => [
            "수정 작업은 Worktrees에서 깨끗한 관리형 작업 트리를 선택해 이 역할에 할당하세요.",
            "編集する場合は Worktrees でクリーンな管理対象ワークツリーを選び、このロールに割り当ててください。",
            "要编辑，请在 Worktrees 中选择干净的受管工作树并分配给此角色。",
        ],
        "Git credentials for fetch/push may differ from the active GitHub CLI account." => [
            "Fetch/Push용 Git 인증 정보는 현재 GitHub CLI 계정과 다를 수 있습니다.",
            "Fetch/Push 用の Git 認証情報は、現在の GitHub CLI アカウントと異なる場合があります。",
            "Fetch/Push 使用的 Git 凭据可能与当前 GitHub CLI 账户不同。",
        ],
        "GitHub origin URL · HTTPS or SSH" => [
            "GitHub 원격 URL · HTTPS 또는 SSH",
            "GitHub リモート URL · HTTPS または SSH",
            "GitHub 远程地址 · HTTPS 或 SSH",
        ],
        "GitHub release assets" => [
            "GitHub 릴리스 파일",
            "GitHub リリースアセット",
            "GitHub 发布资源",
        ],
        "Harness library" => ["하네스 라이브러리", "ハーネスライブラリ", "Harness 库"],
        "ID" => ["ID", "ID", "ID"],
        "Idle stop · 15 min" => [
            "15분 유휴 시 종료",
            "15 分間アイドルで停止",
            "空闲 15 分钟后停止",
        ],
        "Idle stop · 5 min" => [
            "5분 유휴 시 종료",
            "5 分間アイドルで停止",
            "空闲 5 分钟后停止",
        ],
        "Idle stop · 60 min" => [
            "60분 유휴 시 종료",
            "60 分間アイドルで停止",
            "空闲 60 分钟后停止",
        ],
        "Idle stop · off" => ["유휴 종료 끔", "アイドル停止なし", "不在空闲时停止"],
        "Inbox refresh failed. Showing previous results." => [
            "받은 편지함을 새로 고치지 못했습니다. 이전 결과를 표시합니다.",
            "受信トレイを更新できませんでした。前回の結果を表示しています。",
            "收件箱刷新失败，正在显示上次的结果。",
        ],
        "Include private file" => ["비공개 파일 포함", "非公開ファイルを含める", "包含私有文件"],
        "Independent evidence for a selected unknown outcome" => [
            "선택한 미확정 결과를 확인할 별도 근거",
            "選択した未確定の結果を確認する独立した証拠",
            "用于核实所选未确认结果的独立证据",
        ],
        "Independent result evidence" => {
            ["독립적인 결과 근거", "独立した結果の証拠", "独立结果证据"]
        }
        "Integration check" => ["통합 검사", "統合チェック", "集成检查"],
        "LLDB · Debug Adapter Protocol" => [
            "LLDB · 디버그 어댑터 프로토콜",
            "LLDB · デバッグアダプタープロトコル",
            "LLDB · 调试适配器协议",
        ],
        "Limits across all workspaces · USD" => [
            "모든 워크스페이스의 한도 · USD",
            "全ワークスペースの上限 · USD",
            "所有工作区的限额 · USD",
        ],
        "Line and column" => ["줄 및 열", "行と列", "行与列"],
        "Loading prepares the command. It does not start the service." => [
            "불러오기는 명령을 준비합니다. 서비스를 시작하지는 않습니다.",
            "読み込みではコマンドを準備します。サービスは起動しません。",
            "加载会准备命令，但不会启动服务。",
        ],
        "Local Git operations" => ["로컬 Git 작업", "ローカル Git 操作", "本地 Git 操作"],
        "Project preference saved. Nothing launched." => [
            "프로젝트 설정을 저장했습니다. 실행한 프로그램은 없습니다.",
            "設定を保存しました。起動はしていません。",
            "已保存项目设置，未启动程序。",
        ],
        "External editor" => ["외부 편집기", "外部エディター", "外部编辑器"],
        "New local shells" => ["새 로컬 셸", "新しいローカルシェル", "新本地终端"],
        "Review editor location" => [
            "편집기 위치 검토",
            "エディターの位置を確認",
            "检查编辑器位置",
        ],
        "Open in selected editor" => [
            "선택한 편집기에서 열기",
            "選択したエディターで開く",
            "在选定编辑器中打开",
        ],
        "Use Workflows for multiple PowerShell steps" => [
            "여러 PowerShell 단계는 워크플로우에서 실행하세요",
            "複数の PowerShell 手順にはワークフローを使用",
            "请使用工作流运行多个 PowerShell 步骤",
        ],
        "Local IDE bridge" => ["로컬 IDE 연결", "ローカル IDE 連携", "本地 IDE 桥接"],
        "Local backups include groups, bookmarks and private project notes. Stored on this device." => {
            [
                "로컬 백업에는 그룹, 책갈피, 비공개 프로젝트 메모가 포함됩니다. 이 기기에 저장됩니다.",
                "ローカルバックアップにはグループ、ブックマーク、非公開のプロジェクトメモが含まれます。この端末に保存されます。",
                "本地备份包含分组、书签和私有项目备注，并存储在此设备上。",
            ]
        }
        "Local dependency review" => [
            "로컬 의존성 검토",
            "ローカル依存関係の確認",
            "本地依赖项检查",
        ],
        "Local draft · test then build" => [
            "로컬 초안 · 테스트 후 빌드",
            "ローカルの下書き · テスト後にビルド",
            "本地草稿 · 先测试再构建",
        ],
        "Reviewed text · external harness settings unchanged" => [
            "검토한 텍스트만 저장 · 외부 하네스 설정 유지",
            "確認済みテキストのみ保存 · 外部設定は変更しません",
            "仅保存已审阅文本 · 外部配置不变",
        ],
        "Local file or GitHub Markdown permalink" => [
            "로컬 파일 또는 GitHub Markdown 고정 링크",
            "ローカルファイルまたは GitHub Markdown 固定リンク",
            "本地文件或 GitHub Markdown 永久链接",
        ],
        "GitHub · use /blob/<commit SHA>/file.md · URL becomes provenance" => [
            "GitHub · /blob/<커밋 SHA>/file.md 형식 · URL을 출처로 저장",
            "GitHub · /blob/<コミット SHA>/file.md 形式 · URL を出典に保存",
            "GitHub · 使用 /blob/<提交 SHA>/file.md · 保存网址作为来源",
        ],
        "Preview GitHub" => ["GitHub 미리보기", "GitHub プレビュー", "预览 GitHub"],
        "Reading GitHub Markdown…" => [
            "GitHub Markdown 조회 중…",
            "GitHub Markdown を取得中…",
            "正在读取 GitHub Markdown…",
        ],
        "Review untrusted text before installing locally" => [
            "로컬 설치 전 외부 텍스트를 검토하세요",
            "ローカルインストール前に外部テキストを確認してください",
            "本地安装前请审阅外部文本",
        ],
        "Package changed. Preview again." => [
            "패키지가 변경됐습니다. 다시 검토하세요.",
            "パッケージが変更されました。再確認してください。",
            "软件包已更改，请重新预览。",
        ],
        "Local triggers" => ["로컬 트리거", "ローカルトリガー", "本地触发器"],
        "Local update preview" => [
            "로컬 업데이트 미리보기",
            "ローカル更新のプレビュー",
            "本地更新预览",
        ],
        "Local workspace" => ["로컬 작업 공간", "ローカルワークスペース", "本地工作区"],
        "Manual step awaits approval" => [
            "수동 단계 승인 대기 중",
            "手動ステップの承認待ち",
            "手动步骤等待批准",
        ],
        "Merge confirmation only. Deployment status remains unknown." => [
            "병합만 확인합니다. 배포 상태는 알 수 없습니다.",
            "マージのみ確認します。デプロイ状況は不明です。",
            "仅确认合并。部署状态仍未知。",
        ],
        "Missing" => ["없음", "未登録", "缺失"],
        "Mixed" => ["일부 스테이지됨", "一部ステージ済み", "部分已暂存"],
        "Model ID, blank for CLI default" => [
            "모델 ID, 비우면 CLI 기본값",
            "モデル ID。空欄の場合は CLI の既定値",
            "模型 ID，留空使用 CLI 默认值",
        ],
        "Monthly" => ["월간", "月間", "每月"],
        "Needs, comma separated" => [
            "선행 작업 ID · 쉼표로 구분",
            "依存 ID · カンマ区切り",
            "依赖项 ID · 用逗号分隔",
        ],
        "New folder name inside the displayed clone parent or workspace" => [
            "표시된 복제 상위 폴더 또는 워크스페이스 안에 만들 폴더 이름",
            "表示されたクローン親フォルダーまたはワークスペース内に作成するフォルダー名",
            "在显示的克隆父文件夹或工作区内创建的文件夹名称",
        ],
        "New local branch name" => [
            "새 로컬 브랜치 이름",
            "新しいローカルブランチ名",
            "新建本地分支名称",
        ],
        "Nodes and dependencies" => ["노드 및 의존성", "ノードと依存関係", "节点和依赖项"],
        "Only assets with a published SHA-256 are listed. Files are checked after download." => [
            "게시된 SHA-256이 있는 자산만 표시합니다. 파일은 다운로드 후 검사합니다.",
            "公開済みの SHA-256 があるアセットのみ表示します。ファイルはダウンロード後に検証します。",
            "仅列出已发布 SHA-256 的资源。文件会在下载后校验。",
        ],
        "Open issues" => ["열린 이슈", "オープン中の Issue", "未关闭议题"],
        "Optional private JSON path, e.g. memory/global.json, workflows/build.json, return/<project-id>.json. Never shared." => {
            [
                "선택적 비공개 JSON 경로(예: memory/global.json, workflows/build.json, return/<project-id>.json). 공유되지 않습니다.",
                "任意の非公開 JSON パス（例: memory/global.json、workflows/build.json、return/<project-id>.json）。共有されません。",
                "可选的私有 JSON 路径，例如 memory/global.json、workflows/build.json、return/<project-id>.json。不会共享。",
            ]
        }
        "Optional trusted command · temporary checkout, normal user permissions. Unstaged or untracked inputs prevent verification." => {
            [
                "선택 사항인 신뢰 명령 · 임시 체크아웃에서 일반 사용자 권한으로 실행합니다. 스테이징되지 않았거나 추적되지 않는 입력이 있으면 검증하지 않습니다.",
                "任意の信頼済みコマンド · 一時チェックアウトで通常のユーザー権限により実行します。未ステージまたは未追跡の入力がある場合は検証できません。",
                "可选的可信命令 · 在临时检出目录中使用普通用户权限执行。存在未暂存或未跟踪输入时无法验证。",
            ]
        }
        "Ordered branches, comma-separated" => [
            "순서대로 지정할 브랜치 (쉼표로 구분)",
            "順序を指定するブランチ（カンマ区切り）",
            "按顺序填写分支名，以逗号分隔",
        ],
        "Parallel jobs per scheduler" => [
            "스케줄러별 병렬 작업 수",
            "スケジューラーごとの並列ジョブ数",
            "每个调度器的并行任务数",
        ],
        "Possible unused and compatibility hints are local evidence, not proof. No package was changed." => {
            [
                "미사용 가능성 및 호환성 안내는 로컬 근거이며 확정 증거가 아닙니다. 패키지는 변경되지 않았습니다.",
                "未使用や互換性に関するヒントはローカルの根拠であり、確証ではありません。パッケージは変更されていません。",
                "可能未使用及兼容性提示仅为本地线索，并非确证。未更改任何软件包。",
            ]
        }
        "Preferred clone parent for selected account · existing absolute directory" => [
            "선택한 계정의 기본 Clone 상위 폴더 · 기존 절대 경로 디렉터리",
            "選択したアカウントの優先 Clone 親フォルダー · 既存の絶対パスのディレクトリ",
            "所选账户的首选克隆父目录 · 已存在的绝对路径目录",
        ],
        "Private activity history" => ["비공개 활동 기록", "非公開の操作履歴", "私密活动记录"],
        "Processes & ports" => ["프로세스 및 포트", "プロセスとポート", "进程与端口"],
        "Project activity · recorded local events" => [
            "프로젝트 활동 · 기록된 로컬 이벤트",
            "プロジェクトのアクティビティ · ローカル記録",
            "项目活动 · 本地记录的事件",
        ],
        "Project cwd" => [
            "프로젝트 작업 폴더",
            "プロジェクトの作業フォルダー",
            "项目工作目录",
        ],
        "Project cwd is a location hint. It does not grant ownership or permission to stop a process." => {
            [
                "프로젝트 cwd는 위치 정보입니다. 소유권이나 프로세스 중지 권한을 부여하지 않습니다.",
                "プロジェクト cwd は場所の手掛かりです。所有権やプロセス停止の権限は付与しません。",
                "项目 cwd 仅用于提示位置，不会授予所有权或停止进程的权限。",
            ]
        }
        "Project vault references" => [
            "프로젝트 보관함 참조",
            "プロジェクト保管庫の参照",
            "项目保险库引用",
        ],
        "Project version pin" => [
            "프로젝트 버전 고정",
            "プロジェクトのバージョン固定",
            "项目版本固定",
        ],
        "Project-relative file" => [
            "프로젝트 기준 상대 경로 파일",
            "プロジェクト相対パスのファイル",
            "相对于项目的文件路径",
        ],
        "Projects + notes" => ["프로젝트 및 메모", "プロジェクトとメモ", "项目和笔记"],
        "Provenance label" => ["출처 표시", "出所ラベル", "来源标签"],
        "Query" => ["검색어", "検索語", "查询"],
        "New window" => ["새 창", "新規ウィンドウ", "新窗口"],
        "Project folder moved or unavailable. Refresh Projects." => [
            "프로젝트 폴더를 찾지 못했습니다. 프로젝트 목록을 새로 고쳐 주세요.",
            "プロジェクト一覧を更新してください。",
            "项目文件夹不可用，请刷新项目列表。",
        ],
        "Finish your AI request or clear its draft first." => [
            "AI 요청을 마치거나 초안을 지워 주세요. 다른 프로젝트는 새 창에서 열 수 있습니다.",
            "AI の依頼を完了するか下書きを消去してください。別のプロジェクトは新規ウィンドウで開けます。",
            "请完成 AI 请求或清空草稿。其他项目可在新窗口打开。",
        ],
        "Favorite projects" => [
            "즐겨찾는 프로젝트",
            "お気に入りのプロジェクト",
            "收藏的项目",
        ],
        "Recent projects" => ["최근 프로젝트", "最近のプロジェクト", "最近的项目"],
        "Recovered prior external outcome · command did not run in this session" => [
            "이전 외부 작업 결과를 복구했습니다 · 이번 세션에서는 명령을 실행하지 않았습니다",
            "以前の外部操作の結果を復元しました · このセッションではコマンドを実行していません",
            "已恢复之前的外部操作结果 · 本次会话未运行命令",
        ],
        "Relative path · existing directories only" => [
            "상대 경로 · 기존 디렉터리만",
            "相対パス · 既存のディレクトリのみ",
            "相对路径 · 仅限现有目录",
        ],
        "Remove active selection" => ["활성 선택 해제", "選択を解除", "取消当前选择"],
        "Reported workspace diff" => [
            "보고된 워크스페이스 변경 사항",
            "報告されたワークスペースの差分",
            "报告的工作区差异",
        ],
        "Repository owner differs from this account and its listed organizations. Check access before writing." => {
            [
                "저장소 소유자가 이 계정 및 등록된 조직과 다릅니다. 쓰기 전에 접근 권한을 확인하세요.",
                "リポジトリ所有者がこのアカウントと登録済み組織に一致しません。書き込み前にアクセスを確認してください。",
                "仓库所有者与此账户及所属组织不一致。写入前请确认访问权限。",
            ]
        }
        "Required free TCP port (optional)" => [
            "필요한 미사용 TCP 포트(선택)",
            "必要な空き TCP ポート（任意）",
            "所需空闲 TCP 端口（可选）",
        ],
        "Resolve Git index conflicts before applying a stash." => [
            "stash를 적용하기 전에 Git 인덱스 충돌을 해결하세요.",
            "stash を適用する前に Git インデックスの競合を解消してください。",
            "应用 stash 前请先解决 Git 索引冲突。",
        ],
        "Restarts · 1" => ["재시작 1회", "再起動 1 回", "重启 1 次"],
        "Restarts · 2" => ["재시작 2회", "再起動 2 回", "重启 2 次"],
        "Restarts · 3" => ["재시작 3회", "再起動 3 回", "重启 3 次"],
        "Restarts · off" => ["재시작 끔", "再起動なし", "不重启"],
        "Restoration is blocked if current settings changed after this preview." => [
            "이 미리보기 이후 현재 설정이 바뀌면 복원을 차단합니다.",
            "このプレビュー後に現在の設定が変更された場合、復元を中止します。",
            "如果预览后当前设置发生变化，将阻止恢复。",
        ],
        "Restore" => ["복원", "復元", "恢复"],
        "Restore one settings file from a local snapshot" => [
            "로컬 스냅샷에서 설정 파일 하나 복원",
            "ローカルスナップショットから設定ファイルを1つ復元",
            "从本地快照恢复一个设置文件",
        ],
        "Review author" => ["작성자 검토", "作成者を確認", "检查作者"],
        "Review comment body" => ["댓글 내용 검토", "コメント本文を確認", "审核评论内容"],
        "Review external outcome" => [
            "외부 실행 결과 검토",
            "外部処理の結果を確認",
            "检查外部操作结果",
        ],
        "Review request · commands may run outside the sandbox" => [
            "요청 검토 · 명령이 샌드박스 외부에서 실행될 수 있음",
            "リクエストを確認 · コマンドがサンドボックス外で実行される場合があります",
            "检查请求 · 命令可能在沙盒外运行",
        ],
        "Review send" => ["전송 검토", "送信内容を確認", "检查发送内容"],
        "Reviewed Git exchange · local bare repository only" => [
            "검토된 Git 교환 · 로컬 bare 저장소만",
            "確認済み Git 交換 · ローカル bare リポジトリのみ",
            "已审核的 Git 交换 · 仅限本地 bare 仓库",
        ],
        "Role name" => ["역할 이름", "ロール名", "角色名称"],
        "Role scope, blank for project" => [
            "역할 범위, 비우면 프로젝트 전체",
            "ロールの範囲。空欄の場合はプロジェクト全体",
            "角色范围，留空表示整个项目",
        ],
        "Run a command you trust in a temporary Worktree with your user permissions. Generated files may retain it for inspection." => {
            [
                "임시 워크트리에서 사용자 권한으로 신뢰하는 명령을 실행합니다. 생성된 파일은 검토를 위해 남을 수 있습니다.",
                "一時ワークツリーでユーザー権限を使い、信頼できるコマンドを実行します。生成ファイルは確認用に残る場合があります。",
                "将在临时工作树中以您的用户权限运行可信命令。生成的文件可能会保留以供检查。",
            ]
        }
        "Run a foreground command in the workspace root. Only start commands you trust." => [
            "작업 공간 루트에서 명령을 포그라운드로 실행합니다. 신뢰하는 명령만 시작하세요.",
            "ワークスペースのルートでコマンドをフォアグラウンド実行します。信頼できるコマンドのみ起動してください。",
            "在工作区根目录前台运行命令。仅运行你信任的命令。",
        ],
        "Save role" => ["역할 저장", "役割を保存", "保存角色"],
        "Saved profiles only · name:port, name:port · no automatic restart" => [
            "저장된 프로필만 사용 · name:port 형식 · 자동 재시작 안 함",
            "保存済みプロファイルのみ · name:port 形式 · 自動再起動なし",
            "仅使用已保存的配置 · name:port 格式 · 不会自动重启",
        ],
        "Search local packages" => [
            "로컬 패키지 검색",
            "ローカルパッケージを検索",
            "搜索本地软件包",
        ],
        "Secret values stay in the operating system vault. This screen shows names and presence only." => {
            [
                "비밀 값은 운영체제 보관함에 저장됩니다. 이 화면에는 이름과 저장 여부만 표시합니다.",
                "シークレット値は OS の保管庫に保存されます。この画面には名前と保存状態のみ表示します。",
                "机密值保存在操作系统保险库中。此页面仅显示名称和是否存在。",
            ]
        }
        "Select a previous conversation or start a new one. Sending uses the local Codex account and may share project context with the model." => {
            [
                "이전 대화를 선택하거나 새 대화를 시작하세요. 전송에는 로컬 Codex 계정을 사용하며 프로젝트 내용이 모델에 공유될 수 있습니다.",
                "以前の会話を選ぶか、新しく始めます。送信にはローカルの Codex アカウントを使い、プロジェクト情報がモデルに共有される場合があります。",
                "选择之前的对话或开始新对话。发送时使用本地 Codex 账户，项目上下文可能会提供给模型。",
            ]
        }
        "Select clear assignees" => [
            "담당자 전체 해제 선택",
            "全担当者の解除を選択",
            "选择清空负责人",
        ],
        "Select clear labels" => [
            "라벨 전체 삭제 선택",
            "全ラベルの解除を選択",
            "选择清空标签",
        ],
        "Select clear milestone" => [
            "마일스톤 해제 선택",
            "マイルストーンの解除を選択",
            "选择移除里程碑",
        ],
        "Selected" => ["선택됨", "選択済み", "已选择"],
        "Semantic search · local Ollama at 127.0.0.1:11434" => [
            "시맨틱 검색 · 로컬 Ollama 127.0.0.1:11434",
            "セマンティック検索 · ローカル Ollama 127.0.0.1:11434",
            "语义搜索 · 本地 Ollama 127.0.0.1:11434",
        ],
        "Sends your prompt to the selected CLI · configured tools and costs may apply" => [
            "프롬프트를 선택한 CLI로 전송합니다 · 설정된 도구와 비용이 적용될 수 있습니다",
            "プロンプトを選択した CLI に送信します · 設定されたツールや費用が適用される場合があります",
            "将提示发送到所选 CLI · 可能使用已配置的工具并产生费用",
        ],
        "Service executable, docker or docker-compose" => [
            "서비스 실행 파일, docker 또는 docker-compose",
            "サービス実行ファイル、docker または docker-compose",
            "服务可执行文件、docker 或 docker-compose",
        ],
        "Service profile bindings" => [
            "서비스 프로필 연결",
            "サービスプロファイルの関連付け",
            "服务配置绑定",
        ],
        "Service readiness chain" => ["서비스 준비 순서", "サービス準備チェーン", "服务就绪链"],
        "Set values with kitweft-vault PROJECT store NAME using piped stdin. This screen never accepts a secret value." => {
            [
                "파이프로 stdin을 전달해 kitweft-vault PROJECT store NAME 명령으로 값을 설정하세요. 이 화면에는 비밀 값을 입력하지 않습니다.",
                "stdin にパイプ入力し、kitweft-vault PROJECT store NAME コマンドで値を設定してください。この画面ではシークレット値を受け取りません。",
                "通过管道向 stdin 输入，并使用 kitweft-vault PROJECT store NAME 设置值。此页面不会接收机密值。",
            ]
        }
        "Shared document" => ["공유 문서", "共有ドキュメント", "共享文档"],
        "Split" => ["분할", "分割", "拆分"],
        "Stage" => ["스테이지", "ステージ", "暂存"],
        "Stage hunk" => ["변경 블록 스테이지", "変更ブロックをステージ", "暂存更改块"],
        "Stored" => ["저장됨", "保存済み", "已保存"],
        "Switch existing GitHub CLI account · login" => [
            "기존 GitHub CLI 계정으로 전환 · 로그인",
            "既存の GitHub CLI アカウントに切り替え · ログイン",
            "切换现有 GitHub CLI 账户 · 登录",
        ],
        "Tasks run only after Run. Use needs to name earlier tasks. Up to three commands run together." => {
            [
                "Run을 누른 뒤에만 작업을 실행합니다. needs에는 앞선 작업 ID를 지정하세요. 명령은 최대 세 개까지 동시에 실행됩니다.",
                "Run を押した後にのみタスクを実行します。needs には先行タスクの ID を指定してください。コマンドは最大 3 つまで並列実行されます。",
                "仅在点击 Run 后执行任务。使用 needs 指定前置任务 ID。最多同时运行三个命令。",
            ]
        }
        "Test the combined temporary tree. Only the first branch can be staged; commit it and re-test the remainder." => {
            [
                "결합된 임시 트리를 테스트하세요. 첫 번째 브랜치만 스테이징할 수 있습니다. 커밋한 뒤 나머지를 다시 테스트하세요.",
                "結合した一時ツリーをテストしてください。ステージできるのは最初のブランチだけです。コミット後、残りを再テストしてください。",
                "请测试合并后的临时树。只能暂存第一个分支；提交后再测试其余分支。",
            ]
        }
        "The displayed result belongs to a different command. Run the current test before committing." => {
            [
                "표시된 결과는 다른 명령의 결과입니다. 커밋 전에 현재 테스트를 실행하세요.",
                "表示結果は別のコマンドのものです。コミット前に現在のテストを実行してください。",
                "显示的结果来自其他命令。请在提交前运行当前测试。",
            ]
        }
        "The trusted service receives these values. Secret values are not displayed here." => [
            "신뢰된 서비스에 이 값이 전달됩니다. 비밀 값은 여기에 표시되지 않습니다.",
            "信頼済みサービスに値が渡されます。シークレット値は表示されません。",
            "这些值会传递给受信任的服务。此处不显示机密值。",
        ],
        "These commands may download packages or run project code. Review one before adding it to Services." => {
            [
                "이 명령은 패키지를 다운로드하거나 프로젝트 코드를 실행할 수 있습니다. 서비스에 추가하기 전에 검토하세요.",
                "これらのコマンドはパッケージをダウンロードしたり、プロジェクトコードを実行したりする場合があります。サービスに追加する前に確認してください。",
                "这些命令可能下载软件包或运行项目代码。添加到服务前请先审核。",
            ]
        }
        "These controls block Kitweft entry points. They cannot sandbox a running process or revoke access already granted to an external tool." => {
            [
                "이 제어는 Kitweft의 진입점만 차단합니다. 실행 중인 프로세스를 격리하거나 외부 도구에 이미 부여한 접근 권한을 취소할 수 없습니다.",
                "これらの制御は Kitweft の入口を遮断します。実行中のプロセスを隔離したり、外部ツールにすでに許可したアクセスを取り消したりはできません。",
                "这些控制仅阻止 Kitweft 的入口，无法隔离正在运行的进程，也无法撤销已授予外部工具的访问权限。",
            ]
        }
        "Trusted local clones · one absolute path per line. Git status may run configured filters. Tracking counts use local refs." => {
            [
                "신뢰하는 로컬 복제본 · 한 줄에 절대 경로 하나. Git status에서 설정된 필터가 실행될 수 있습니다. 추적 수는 로컬 참조를 기준으로 합니다.",
                "信頼するローカルクローン · 1 行に絶対パスを 1 つ入力。Git status は設定済みのフィルターを実行する場合があります。追跡数はローカル参照に基づきます。",
                "可信本地克隆 · 每行填写一个绝对路径。Git status 可能运行已配置的过滤器。跟踪计数依据本地引用。",
            ]
        }
        "Type · Agent" => ["유형 · 에이전트", "種類 · エージェント", "类型 · 智能体"],
        "Type · Skill" => ["유형 · 스킬", "種類 · スキル", "类型 · 技能"],
        "Unbind" => ["연결 해제", "関連付けを解除", "解除绑定"],
        "Unknown" => ["미확인", "不明", "未知"],
        "Unstage" => ["스테이지 해제", "ステージ解除", "取消暂存"],
        "Unstage hunk" => [
            "변경 블록 스테이지 해제",
            "変更ブロックのステージを解除",
            "取消暂存更改块",
        ],
        "Up to eight saved UTF-8 files, 4 KiB each. Enter one project-relative path per line." => [
            "UTF-8 파일을 최대 8개까지 저장하며 파일당 4KiB입니다. 프로젝트 기준 상대 경로를 한 줄에 하나씩 입력하세요.",
            "UTF-8 ファイルを最大8件、各4KiBまで保存できます。プロジェクト相対パスを1行に1つ入力してください。",
            "最多保存 8 个 UTF-8 文件，每个不超过 4 KiB。每行输入一个项目相对路径。",
        ],
        "Values are resolved from the OS vault only after confirmation." => [
            "확인한 뒤에만 OS 보관함에서 값을 가져옵니다.",
            "確認後にのみ OS の保管庫から値を取得します。",
            "仅在确认后才从操作系统凭据库读取值。",
        ],
        "Verify the external outcome independently. Local exit status is insufficient." => [
            "외부 작업의 결과를 별도로 확인하세요. 로컬 종료 상태만으로는 충분하지 않습니다.",
            "外部処理の結果を独立して確認してください。ローカルの終了ステータスだけでは不十分です。",
            "请独立核实外部操作结果。仅凭本地退出状态不足以确认。",
        ],
        "Version" => ["버전", "バージョン", "版本"],
        "Workspace" => ["작업 공간", "ワークスペース", "工作区"],
        "Workspace appearance" => ["작업 공간 모양", "ワークスペースの外観", "工作区外观"],
        "accent = mint, sky, amber, lilac · font = system, mono, serif · toolbar opacity = 75–100" => {
            [
                "포인트 색상 = mint, sky, amber, lilac · 글꼴 = system, mono, serif · 도구 모음 투명도 = 75–100",
                "アクセント色 = mint, sky, amber, lilac · フォント = system, mono, serif · ツールバーの不透明度 = 75–100",
                "强调色 = mint、sky、amber、lilac · 字体 = system、mono、serif · 工具栏不透明度 = 75–100",
            ]
        }
        "compact, icons and motion accept true or false. Low-resource mode disables the title animation." => {
            [
                "compact, icons, motion에는 true 또는 false를 입력합니다. 저자원 모드에서는 제목 애니메이션이 꺼집니다.",
                "compact、icons、motion には true または false を指定します。低リソースモードではタイトルアニメーションを無効にします。",
                "compact、icons 和 motion 接受 true 或 false。低资源模式会关闭标题动画。",
            ]
        }
        "stack:rust   tag:backend   group:team   path:api   note:review   parent:app" => [
            "stack:rust   tag:backend   group:team   path:api   note:review   parent:app",
            "stack:rust   tag:backend   group:team   path:api   note:review   parent:app",
            "stack:rust   tag:backend   group:team   path:api   note:review   parent:app",
        ],
        "team/build@1 · avoid secrets" => [
            "team/build@1 · 비밀 정보 입력 금지",
            "team/build@1 · シークレットを含めないでください",
            "team/build@1 · 请勿包含机密信息",
        ],
        "✓ Editor paths" => ["✓ 편집기 경로", "✓ エディターのパス", "✓ 编辑器路径"],
        "✓ Groups" => ["✓ 그룹", "✓ グループ", "✓ 分组"],
        "✓ Include private file" => [
            "✓ 비공개 파일 포함",
            "✓ 非公開ファイルを含める",
            "✓ 包含私有文件",
        ],
        "✓ Projects + notes" => ["✓ 프로젝트 및 메모", "✓ プロジェクトとメモ", "✓ 项目和笔记"],
        "✓ Send" => ["✓ 보내기", "✓ 送信", "✓ 发送"],
        "✓ Split" => ["✓ 분할", "✓ 分割", "✓ 拆分"],
        "2 jobs" => ["작업 2개", "2 ジョブ", "2 个任务"],
        "3 jobs" => ["작업 3개", "3 ジョブ", "3 个任务"],
        "Absolute lldb-dap path" => [
            "lldb-dap 절대 경로",
            "lldb-dap の絶対パス",
            "lldb-dap 绝对路径",
        ],
        "Advisory file" => ["보안 권고 파일", "セキュリティ勧告ファイル", "安全公告文件"],
        "Archive path" => ["압축 파일 경로", "アーカイブのパス", "压缩包路径"],
        "Arguments" => ["실행 인자", "引数", "命令参数"],
        "Assignees" => ["담당자", "担当者", "负责人"],
        "Author name" => ["작성자 이름", "作成者名", "作者姓名"],
        "Bare repository path" => ["베어 저장소 경로", "ベアリポジトリのパス", "裸仓库路径"],
        "Branch or commit message" => [
            "브랜치 이름 또는 커밋 메시지",
            "ブランチ名またはコミットメッセージ",
            "分支名或提交信息",
        ],
        "Breakpoint line" => ["중단점 줄 번호", "ブレークポイントの行番号", "断点行号"],
        "Clone folder" => ["복제 폴더", "クローン先フォルダー", "克隆目录"],
        "Clone parent" => ["복제 상위 폴더", "クローン先の親フォルダー", "克隆父目录"],
        "Code editor" => ["코드 편집기", "コードエディター", "代码编辑器"],
        "Column" => ["열", "列", "列"],
        "Compose file" => ["Compose 파일", "Compose ファイル", "Compose 文件"],
        "Download folder" => ["다운로드 폴더", "ダウンロードフォルダー", "下载目录"],
        "Edit instructions" => ["수정 지시", "編集指示", "编辑指令"],
        "Exchange folder" => ["교환 폴더", "交換フォルダー", "交换目录"],
        "Executable" => ["실행 파일", "実行ファイル", "可执行文件"],
        "Executable in project" => [
            "프로젝트 안의 실행 파일",
            "プロジェクト内の実行ファイル",
            "项目中的可执行文件",
        ],
        "File contents" => ["파일 내용", "ファイルの内容", "文件内容"],
        "GitHub login" => ["GitHub 로그인 이름", "GitHub ログイン名", "GitHub 登录名"],
        "GitHub repository" => ["GitHub 저장소", "GitHub リポジトリ", "GitHub 仓库"],
        "History archive" => ["이력 보관 파일", "履歴アーカイブ", "历史归档"],
        "Ignore pattern" => ["제외 패턴", "除外パターン", "忽略模式"],
        "Interval" => ["간격", "間隔", "间隔"],
        "Issue number" => ["이슈 번호", "Issue 番号", "议题编号"],
        "Labels" => ["라벨", "ラベル", "标签"],
        "Line" => ["줄", "行", "行"],
        "Local clone paths" => ["로컬 복제 경로", "ローカルのクローンパス", "本地克隆路径"],
        "Low · 1" => ["저사양 · 1개", "軽量 · 1 件", "低负载 · 1 个"],
        "Manifest path" => ["매니페스트 경로", "マニフェストのパス", "清单路径"],
        "Message draft" => ["메시지 초안", "メッセージの下書き", "消息草稿"],
        "Milestone" => ["마일스톤", "マイルストーン", "里程碑"],
        "Model" => ["모델", "モデル", "模型"],
        "Node ID" => ["노드 ID", "ノード ID", "节点 ID"],
        "Origin URL" => ["원격 저장소 URL", "リモート URL", "远程仓库 URL"],
        "Outcome evidence" => ["결과 확인 근거", "結果の確認資料", "结果验证依据"],
        "Package name" => ["패키지 이름", "パッケージ名", "软件包名称"],
        "Port" => ["포트", "ポート", "端口"],
        "Project files" => ["프로젝트 파일", "プロジェクトファイル", "项目文件"],
        "Project setting" => ["프로젝트 설정", "プロジェクト設定", "项目设置"],
        "Remote directory" => ["원격 폴더", "リモートディレクトリ", "远程目录"],
        "Replace" => ["바꾸기", "置換", "替换"],
        "Repositories to clone" => ["복제할 저장소", "クローンするリポジトリ", "待克隆的仓库"],
        "Repository URL" => ["저장소 URL", "リポジトリ URL", "仓库 URL"],
        "Rule ID" => ["규칙 ID", "ルール ID", "规则 ID"],
        "SSH destination" => ["SSH 연결 대상", "SSH 接続先", "SSH 连接目标"],
        "Saved outcome evidence" => [
            "저장된 결과의 근거",
            "保存済み結果の確認資料",
            "已保存的结果依据",
        ],
        "Search catalog" => ["목록 검색", "カタログを検索", "搜索目录"],
        "Search projects" => ["프로젝트 검색", "プロジェクトを検索", "搜索项目"],
        "Search sessions" => ["세션 검색", "セッションを検索", "搜索会话"],
        "Secret name" => ["비밀값 이름", "シークレット名", "密钥名称"],
        "Service command" => ["서비스 명령", "サービスのコマンド", "服务命令"],
        "Snapshot ID" => ["스냅샷 ID", "スナップショット ID", "快照 ID"],
        "Source" => ["출처", "出典", "来源"],
        "Source in project" => [
            "프로젝트 안의 소스 파일",
            "プロジェクト内のソースファイル",
            "项目中的源文件",
        ],
        "Subject" => ["주제", "件名", "主题"],
        "Summary" => ["요약", "概要", "摘要"],
        "Sync URL" => ["동기화 URL", "同期 URL", "同步 URL"],
        "Tag name" => ["태그 이름", "タグ名", "标签名称"],
        "Target branch" => ["대상 브랜치", "対象ブランチ", "目标分支"],
        "Template" => ["템플릿", "テンプレート", "模板"],
        "Template name" => ["템플릿 이름", "テンプレート名", "模板名称"],
        "Terminal command" => ["터미널 명령", "ターミナルコマンド", "终端命令"],
        "Test command" => ["테스트 명령", "テストコマンド", "测试命令"],
        "Title" => ["제목", "タイトル", "标题"],
        "Tool input" => ["도구 입력", "ツールへの入力", "工具输入"],
        "Workflow JSON" => ["워크플로우 JSON", "ワークフロー JSON", "工作流 JSON"],
        "Workflow instructions" => ["워크플로우 지시", "ワークフローの指示", "工作流指令"],
        "Worktree name" => ["워크트리 이름", "ワークツリー名", "工作树名称"],
        "Month · UTC" => ["이번 달 · UTC", "今月 · UTC", "本月 · UTC"],
        "Today · UTC" => ["오늘 · UTC", "今日 · UTC", "今天 · UTC"],
        "All workspaces" => ["모든 작업 공간", "全ワークスペース", "所有工作区"],
        "Requests" => ["요청 수", "リクエスト数", "请求数"],
        "Tokens" => ["토큰 수", "トークン数", "令牌数"],
        "Estimated per request · project average this month" => [
            "요청당 예상 비용 · 이번 달 프로젝트 평균",
            "リクエスト単価の目安 · 今月のプロジェクト平均",
            "每次请求预估费用 · 本月项目平均值",
        ],
        "No estimate · incomplete cost history" => [
            "비용 기록이 불완전해 추정할 수 없습니다",
            "費用記録が不完全なため推定できません",
            "费用记录不完整，无法估算",
        ],
        "Requests with incomplete cost" => [
            "비용 정보가 불완전한 요청 수",
            "費用情報が不完全なリクエスト数",
            "费用信息不完整的请求数",
        ],
        "Requests without token counts" => [
            "토큰 정보가 없는 요청 수",
            "トークン数不明のリクエスト数",
            "缺少令牌数的请求数",
        ],
        "Recorded-spend limit disabled" => [
            "기록된 비용 기준 한도 꺼짐",
            "記録額の上限なし",
            "已停用记录支出限额",
        ],
        "Remaining based on recorded spend" => [
            "기록된 비용 기준 잔액",
            "記録額に基づく残額",
            "按已记录支出计算的余额",
        ],
        "Incomplete cost data" => [
            "비용 정보가 불완전합니다",
            "費用情報が不完全です",
            "费用数据不完整",
        ],
        "Excludes unrecorded and in-flight charges" => [
            "미기록 비용과 진행 중인 요청 비용 제외",
            "未記録分と処理中の料金を除く",
            "不含未记录和处理中的费用",
        ],
        "Codex limit reached. Refresh account usage or review another provider." => [
            "Codex 한도에 도달했습니다. 계정 사용량을 갱신하거나 다른 제공자를 검토하세요.",
            "Codex の上限です。使用量を更新するか別のプロバイダーを確認してください。",
            "已达到 Codex 限额。请刷新账户用量或检查其他提供商。",
        ],
        "Suggestion changed. Review the new provider before choosing." => [
            "추천이 바뀌었습니다. 새 제공자를 확인한 뒤 선택하세요.",
            "候補が変更されました。新しい候補を確認して選択してください。",
            "推荐已更改，请确认新提供商后选择。",
        ],
        "Ollama server and installed models not checked" => [
            "Ollama 서버 및 설치 모델 미확인",
            "Ollama サーバーと導入済みモデルは未確認",
            "尚未检查 Ollama 服务和已安装模型",
        ],
        "Suggest alternative" => ["다른 제공자 추천", "別の候補を提案", "推荐其他提供商"],
        "Choose suggestion" => ["추천 선택", "候補を選択", "选择推荐"],
        "Request allowed" => ["요청 허용", "リクエスト許可", "请求已允许"],
        "Latest completed request at refresh" => [
            "새로고침 시점의 마지막 완료 요청",
            "更新時の直近の完了リクエスト",
            "刷新时最近完成的请求",
        ],
        "Limit warning" => ["한도 경고", "上限の警告", "额度警告"],
        "Limit rejected · temporarily excluded from suggestions" => [
            "한도 도달로 요청 거절 · 추천에서 잠시 제외",
            "上限により拒否 · 一時的に候補から除外",
            "因额度限制被拒绝 · 暂时不推荐",
        ],
        "Codex account at refresh" => [
            "새로고침 시점의 Codex 계정",
            "更新時の Codex アカウント",
            "刷新时的 Codex 账户",
        ],
        "Codex limit reached · excluded from suggestions until reset or a new reading" => [
            "Codex 한도 도달 · 한도 초기화 또는 재조회 전까지 추천에서 제외",
            "Codex の上限に到達 · リセットまたは再取得まで候補から除外",
            "已达到 Codex 限额 · 重置或重新查询前不再推荐",
        ],
        "Finish typing or shorten the expertise filter to 256 bytes." => [
            "입력을 마치거나 전문 분야를 256바이트 이하로 줄이세요.",
            "入力を確定するか、専門分野を256バイト以内にしてください。",
            "请完成输入或将专长筛选条件缩短至 256 字节以内。",
        ],
        "Skipped invalid role profiles" => [
            "건너뛴 잘못된 역할 프로필",
            "スキップした無効な役割プロファイル",
            "已跳过的无效角色配置",
        ],
        "Role filter at refresh" => [
            "새로고침 시점의 역할 필터",
            "更新時の役割フィルター",
            "刷新时的角色筛选条件",
        ],
        "Any expertise" => ["모든 전문 분야", "すべての専門分野", "所有专长"],
        "Matching profiles" => [
            "일치하는 프로필 수",
            "一致するプロファイル数",
            "匹配的配置数",
        ],
        "No saved role matches. Edit a role in Mission or clear the filters." => [
            "일치하는 역할이 없습니다. 미션에서 역할을 수정하거나 필터를 초기화하세요.",
            "該当する役割がありません。ミッションで役割を編集するか、フィルターを解除してください。",
            "没有匹配的角色。请在任务中编辑角色或清除筛选条件。",
        ],
        "Role lookup unavailable" => ["역할 조회 실패", "役割を取得できません", "无法查询角色"],
        "Suggested from recent local records" => [
            "최근 로컬 기록 기반 추천",
            "最近のローカル記録に基づく提案",
            "基于近期本地记录的推荐",
        ],
        "Provider quota unverified · check permission before using" => [
            "공급자 한도 미확인 · 사용 전 권한 확인 필요",
            "提供元の利用枠は未確認 · 使用前に権限を確認",
            "供应商配额未核实 · 使用前请检查权限",
        ],
        "Recorded spending cap reached · no provider suggested" => [
            "기록된 비용이 한도에 도달해 공급자를 추천하지 않습니다",
            "記録額が上限に達したため候補はありません",
            "已记录支出达到上限，暂不推荐供应商",
        ],
        "A typical request may exceed the remaining budget · choose manually" => [
            "평소 요청 비용이 잔액을 넘을 수 있습니다 · 직접 선택하세요",
            "通常のリクエストが残額を超える可能性があります · 手動で選択してください",
            "常规请求可能超出剩余预算 · 请手动选择",
        ],
        "Cost records incomplete under active cap · choose manually" => [
            "한도가 설정됐지만 비용 기록이 불완전합니다 · 직접 선택하세요",
            "上限設定中ですが費用記録が不完全です · 手動で選択してください",
            "已设置限额，但费用记录不完整 · 请手动选择",
        ],
        "Provider history older than 14 days · choose manually" => [
            "공급자 기록이 14일보다 오래됐습니다 · 직접 선택하세요",
            "提供元の記録が14日より前です · 手動で選択してください",
            "供应商记录已超过 14 天 · 请手动选择",
        ],
        "No qualifying local evidence for this priority · choose manually" => [
            "선택한 기준에 맞는 로컬 기록이 없습니다 · 직접 선택하세요",
            "この条件に合うローカル記録がありません · 手動で選択してください",
            "没有符合此优先条件的本地记录 · 请手动选择",
        ],
        "Provider default" => ["공급자 기본 모델", "提供元の既定モデル", "供应商默认模型"],
        "Provider-level history only" => [
            "공급자 단위 기록만 반영",
            "提供元単位の記録のみ",
            "仅使用供应商级别的记录",
        ],
        "Recorded-spend limits saved" => [
            "기록된 비용 기준 한도를 저장했습니다",
            "記録額の上限を保存しました",
            "已保存记录支出限额",
        ],
        "Reported by providers on this device" => [
            "이 기기에서 공급자가 보고한 사용량",
            "この端末で提供元が報告した使用量",
            "供应商在此设备上报告的用量",
        ],
        "Limits saved but refresh failed" => [
            "한도를 저장했으나 새로고침에 실패했습니다",
            "上限を保存しましたが更新できませんでした",
            "限额已保存，但刷新失败",
        ],
        "Enter 0 to disable a limit, or a positive dollar amount." => [
            "한도를 끄려면 0을, 설정하려면 양수 금액을 달러로 입력하세요.",
            "上限を無効にするには0、設定するには正のドル金額を入力してください。",
            "输入 0 停用限额，或输入大于零的美元金额。",
        ],
        "Finish typing first" => [
            "먼저 입력을 마치세요",
            "先に入力を確定してください",
            "请先完成输入",
        ],
        "Checking account limits…" => [
            "계정 한도 확인 중…",
            "アカウントの上限を確認中…",
            "正在检查账户限额…",
        ],
        "Usage not requested" => [
            "사용량을 조회하지 않았습니다",
            "使用量は未取得です",
            "尚未查询用量",
        ],
        "Usage unavailable" => [
            "사용량을 확인할 수 없습니다",
            "使用量を確認できません",
            "无法获取用量",
        ],
        "Session tokens unavailable" => [
            "세션 토큰 수 미확인",
            "セッションのトークン数は不明です",
            "会话令牌数未知",
        ],
        "Session tokens" => ["세션 토큰 수", "セッションのトークン数", "会话令牌数"],
        "primary" => ["기본 한도", "主な上限", "主要限额"],
        "secondary" => ["추가 한도", "追加の上限", "次要限额"],
        "refresh usage" => ["사용량 다시 조회", "使用量を再取得", "刷新用量"],
        "resets in" => ["초기화까지", "リセットまで", "距重置"],
        "used" => ["사용", "使用済み", "已用"],
        "left" => ["남음", "残り", "剩余"],
        "Project overview" => ["프로젝트 개요", "プロジェクト概要", "项目概览"],
        "Local Git snapshot" => [
            "로컬 Git 조회 결과",
            "ローカル Git の確認結果",
            "本地 Git 检查结果",
        ],
        "Tracking uses the last fetched refs. Refresh after changes." => [
            "원격 차이는 마지막으로 가져온 참조 기준입니다. 변경 후 다시 조회하세요.",
            "リモートとの差分は前回取得した参照が基準です。変更後は再確認してください。",
            "远程差异以上次获取的引用为准。更改后请刷新。",
        ],
        "Showing the first 12 files" => [
            "처음 12개 파일만 표시합니다",
            "先頭の12ファイルを表示しています",
            "仅显示前 12 个文件",
        ],
        "Refresh GitHub in Remotes to see pull requests" => [
            "원격 저장소에서 GitHub를 새로고침하면 PR을 볼 수 있습니다",
            "リモートで GitHub を更新するとプルリクエストが表示されます",
            "在远程仓库中刷新 GitHub 以查看拉取请求",
        ],
        "No open pull requests in the last check" => [
            "최근 조회 시 열린 PR이 없습니다",
            "前回の確認時点で未完了のプルリクエストはありません",
            "上次检查时没有开放的拉取请求",
        ],
        "Showing the first 5 pull requests" => [
            "처음 5개 PR만 표시합니다",
            "先頭の5件のみ表示しています",
            "仅显示前 5 个拉取请求",
        ],
        "No Git repository detected" => [
            "Git 저장소를 찾지 못했습니다",
            "Git リポジトリが見つかりません",
            "未检测到 Git 仓库",
        ],
        "Services and ports" => ["서비스와 포트", "サービスとポート", "服务和端口"],
        "No live services in this window" => [
            "이 창에서 실행 중인 서비스가 없습니다",
            "このウィンドウで実行中のサービスはありません",
            "此窗口中没有正在运行的服务",
        ],
        "AI activity and next actions" => [
            "AI 활동과 다음 작업",
            "AI の活動と次の操作",
            "AI 活动和后续操作",
        ],
        "No active AI tasks in this window" => [
            "이 창에서 진행 중인 AI 작업이 없습니다",
            "このウィンドウで進行中の AI タスクはありません",
            "此窗口中没有正在执行的 AI 任务",
        ],
        "Official documentation URL" => {
            ["공식 문서 주소", "公式ドキュメントの URL", "官方文档地址"]
        }
        "Command examples · one per line" => [
            "명령 예시 · 한 줄에 하나씩",
            "コマンド例 · 1行に1件",
            "命令示例 · 每行一条",
        ],
        "Requested action" => ["원하는 동작", "実行したい操作", "目标操作"],
        "Prepare adapter request" => [
            "어댑터 요청 준비",
            "アダプターの依頼を準備",
            "准备适配器请求",
        ],
        "Review adapter proposal" => ["어댑터 제안 검토", "アダプター案を確認", "检查适配器建议"],
        "Review the adapter request and selected provider before sending." => [
            "전송 전 요청 내용과 선택한 공급자를 확인하세요.",
            "送信前に依頼内容と提供元を確認してください。",
            "发送前请检查请求内容和所选供应商。",
        ],
        "Adapter inputs changed. Prepare a new draft." => [
            "어댑터 입력이 변경됐습니다. 초안을 다시 준비하세요.",
            "入力が変更されました。下書きを作り直してください。",
            "输入已更改，请重新准备草稿。",
        ],
        "Review the local draft. No program has run." => [
            "로컬 초안을 검토하세요. 프로그램은 실행되지 않았습니다.",
            "ローカルの下書きを確認してください。プログラムは未実行です。",
            "请检查本地草稿。程序尚未运行。",
        ],
        "Draft saved. Preview import to review permissions." => [
            "초안을 저장했습니다. 가져오기 미리보기에서 권한을 검토하세요.",
            "下書きを保存しました。取り込み前に権限を確認してください。",
            "草稿已保存。请在导入预览中检查权限。",
        ],
        "Draft an adapter from documentation" => [
            "문서에서 어댑터 초안 만들기",
            "ドキュメントからアダプター案を作成",
            "从文档生成适配器草稿",
        ],
        "Use the name and executable above. Only the URL, examples and task go into the AI draft. Verify the source yourself." => {
            [
                "위의 이름과 실행 파일을 사용합니다. AI 초안에는 주소·예시·요청만 넣습니다. 문서 출처를 직접 확인하세요.",
                "上記の名前と実行ファイルを使用します。AI の下書きに含めるのは URL、例、依頼のみです。出典を確認してください。",
                "使用上方的名称和可执行文件。AI 草稿仅包含网址、示例和任务。请自行核实来源。",
            ]
        }
        "New absolute path ending in .kitweft.json" => [
            ".kitweft.json으로 끝나는 새 파일의 절대 경로",
            "末尾が .kitweft.json の新しい絶対パス",
            "以 .kitweft.json 结尾的新文件绝对路径",
        ],
        "Save adapter draft" => ["어댑터 초안 저장", "アダプター案を保存", "保存适配器草稿"],
        "Discard adapter draft" => ["어댑터 초안 폐기", "アダプター案を破棄", "放弃适配器草稿"],
        "Figma file URL" => ["Figma 파일 주소", "Figma ファイルの URL", "Figma 文件网址"],
        "Preview Figma link" => ["Figma 링크 검토", "Figma リンクを確認", "检查 Figma 链接"],
        "Open reviewed Figma link" => [
            "검토한 Figma 링크 열기",
            "確認した Figma リンクを開く",
            "打开已检查的 Figma 链接",
        ],
        "Cancel link" => ["링크 열기 취소", "リンクをキャンセル", "取消打开链接"],
        "Only the file ID and optional node are sent to the system link handler. Figma or a browser may open." => {
            [
                "파일 ID와 선택한 노드만 시스템에 전달합니다. Figma 또는 브라우저가 열릴 수 있습니다.",
                "ファイル ID と任意のノードのみをシステムに渡します。Figma またはブラウザーが開く場合があります。",
                "仅向系统传递文件 ID 和可选节点。可能会打开 Figma 或浏览器。",
            ]
        }
        "Figma link handed to the system. Opening is not verified." => [
            "시스템에 Figma 링크를 전달했습니다. 실제 열림은 확인되지 않았습니다.",
            "Figma リンクをシステムに渡しました。開いたかどうかは未確認です。",
            "已将 Figma 链接交给系统，尚未确认是否打开。",
        ],
        "Link handed off but the receipt could not be updated." => [
            "링크를 전달했지만 기록 갱신에 실패했습니다.",
            "リンクを渡しましたが記録を更新できませんでした。",
            "链接已交给系统，但记录更新失败。",
        ],
        "Open this project with the matching Unity Hub editor. Unity may run project code." => [
            "버전이 일치하는 Unity Hub 에디터로 엽니다. 프로젝트 코드가 실행될 수 있습니다.",
            "一致する Unity Hub のエディターで開きます。プロジェクトコードが実行される可能性があります。",
            "用版本匹配的 Unity Hub 编辑器打开。可能运行项目代码。",
        ],
        "Local version or help only. No containers are started." => [
            "로컬 버전이나 도움말만 조회합니다. 컨테이너를 시작하지 않습니다.",
            "ローカルのバージョンまたはヘルプのみ確認します。コンテナーは起動しません。",
            "仅检查本地版本或帮助，不启动容器。",
        ],
        "Relative .blend file" => [
            ".blend 파일 상대 경로",
            ".blend ファイルの相対パス",
            ".blend 文件相对路径",
        ],
        "Input for {input}" => [
            "{input}에 사용할 값",
            "{input} に渡す値",
            "用于 {input} 的值",
        ],
        "Imported from .mcp.json · unsigned · discovery only" => [
            ".mcp.json에서 가져옴 · 서명 없음 · 목록 조회 전용",
            ".mcp.json から取得 · 署名なし · 一覧取得のみ",
            "从 .mcp.json 导入 · 未签名 · 仅发现",
        ],
        "Craft Anything CLI doctor checks the local installation" => [
            "Craft Anything CLI doctor로 로컬 설치 확인",
            "Craft Anything CLI doctor でローカル環境を確認",
            "使用 Craft Anything CLI doctor 检查本地安装",
        ],
        "Open the selected workspace" => [
            "선택한 작업 공간 열기",
            "選択したワークスペースを開く",
            "打开所选工作区",
        ],
        "Role provider" => ["역할 공급자", "役割の提供元", "角色供应商"],
        "Model required" => ["모델 지정 필요", "モデルの指定が必要", "必须指定模型"],
        "Choose an installed local Ollama model, including its tag." => [
            "설치된 Ollama 로컬 모델 이름과 태그를 입력하세요.",
            "インストール済みのローカル Ollama モデル名とタグを入力してください。",
            "请输入已安装的本地 Ollama 模型名称及标签。",
        ],
        "OpenCode model · provider/model or blank for default" => [
            "OpenCode 모델 · 공급자/모델 형식, 기본값은 빈칸",
            "OpenCode モデル · provider/model、空欄で既定値",
            "OpenCode 模型 · provider/model，留空使用默认值",
        ],
        "Aider model · blank for configured default" => [
            "Aider 모델 · 비우면 설정된 기본값 사용",
            "Aider モデル · 空欄で設定済みの既定値",
            "Aider 模型 · 留空使用已配置的默认值",
        ],
        "Reported cost" => ["보고된 비용", "報告された費用", "已报告费用"],
        "Last attempt" => ["마지막 시도", "最後の試行", "最近一次尝试"],
        "Started attempts" => ["시작한 시도", "開始した試行", "已开始的尝试"],
        "Cost unavailable" => ["비용 미확인", "費用不明", "费用未知"],
        "Tokens unavailable" => ["토큰 수 미확인", "トークン数不明", "令牌数未知"],
        "Provider changed. Choose a model and review the request again." => [
            "공급자를 변경했습니다. 모델을 선택하고 요청을 다시 검토하세요.",
            "提供元を変更しました。モデルを選択し、依頼を再確認してください。",
            "已更改供应商。请选择模型并重新检查请求。",
        ],
        "Live editing conflict · publishing paused" => [
            "공동 편집 충돌 · 공유 반영 일시 정지",
            "共同編集の競合 · 公開を一時停止",
            "协作编辑冲突 · 已暂停发布",
        ],
        "Shared copy at review" => ["검토 시점의 공유본", "確認時の共有版", "检查时的共享副本"],
        "Compare conflicts" => ["충돌 구간 비교", "競合箇所を比較", "比较冲突"],
        "Preview whole shared copy" => [
            "공유본 전체 미리보기",
            "共有版全体をプレビュー",
            "预览完整共享副本",
        ],
        "Preview whole draft" => [
            "내 초안 전체 미리보기",
            "下書き全体をプレビュー",
            "预览完整草稿",
        ],
        "Conflict" => ["충돌", "競合", "冲突"],
        "Original" => ["원본", "元の内容", "原始内容"],
        "Your draft" => ["내 초안", "自分の下書き", "我的草稿"],
        "Empty" => ["비어 있음", "空", "空"],
        "Use my change" => ["내 변경 선택", "自分の変更を選択", "选择我的更改"],
        "Use peer change" => ["상대 변경 선택", "相手の変更を選択", "选择对方的更改"],
        "Peer selected" => ["상대 변경 선택됨", "相手の変更を選択中", "已选择对方的更改"],
        "Draft selected" => ["내 변경 선택됨", "自分の変更を選択中", "已选择我的更改"],
        "No choice yet" => ["미선택", "未選択", "尚未选择"],
        "Preview combined changes" => ["병합 결과 미리보기", "統合結果を確認", "预览合并结果"],
        "Complete result" => ["최종 결과", "最終結果", "最终结果"],
        "Confirm replacing my draft" => [
            "내 초안 교체 확인",
            "下書きの置換を確定",
            "确认替换我的草稿",
        ],
        "Confirm publishing reviewed result" => [
            "검토한 결과 공유 확인",
            "確認した結果の公開を確定",
            "确认发布已检查的结果",
        ],
        "Draft changed. Compare again." => [
            "초안이 바뀌었습니다. 다시 비교하세요.",
            "下書きが変更されました。再度比較してください。",
            "草稿已更改，请重新比较。",
        ],
        "Choose a side for each conflict, then review the complete result." => [
            "각 충돌 구간에서 적용할 변경을 고른 뒤 최종 결과를 확인하세요.",
            "競合ごとに変更を選び、最後に全体を確認してください。",
            "为每处冲突选择更改，然后检查完整结果。",
        ],
        "Comparison too large. Review the complete copies." => [
            "구간별 비교 범위를 초과했습니다. 문서 전체를 검토하세요.",
            "比較可能な範囲を超えました。全文を確認してください。",
            "超出分段比较范围，请检查完整副本。",
        ],
        "Check the complete result before applying" => [
            "적용 전에 최종 결과를 확인하세요",
            "適用前に全体を確認してください",
            "应用前请检查完整结果",
        ],
        "Choose all conflicts or compare again" => [
            "모든 충돌 구간을 선택하거나 다시 비교하세요",
            "すべての競合で変更を選ぶか、再度比較してください",
            "请选择所有冲突或重新比较",
        ],
        "Resolution applied. Project file unchanged." => [
            "충돌 해결 완료. 프로젝트 파일은 그대로입니다.",
            "競合を解決しました。プロジェクトファイルは未変更です。",
            "已解决冲突，项目文件未更改。",
        ],
        "Shared file changed again. Your draft was kept." => [
            "공유 파일이 다시 변경됐습니다. 내 초안은 유지했습니다.",
            "共有ファイルが再度変更されました。下書きは保持されています。",
            "共享文件再次更改，已保留你的草稿。",
        ],
        "Open file" => ["열린 파일", "開いているファイル", "已打开的文件"],
        "Mission role" => ["미션 역할", "ミッションの役割", "任务角色"],
        "Unsaved" => ["저장 안 됨", "未保存", "未保存"],
        "SSH terminal" => ["SSH 터미널", "SSH ターミナル", "SSH 终端"],
        "Exited" => ["종료됨", "終了", "已退出"],
        "# open work · @ projects" => [
            "# 열린 작업 · @ 프로젝트",
            "# 作業中 · @ プロジェクト",
            "# 已打开的工作 · @ 项目",
        ],
        _ => return english,
    };
    values[language as usize - 1]
}

#[cfg(test)]
mod tests {
    #[::core::prelude::v1::test]
    fn static_buttons_and_tools_have_localized_entries() {
        use super::{Language, localized};
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let catalog = std::fs::read_to_string(root.join("locale.rs")).unwrap();
        for entry in std::fs::read_dir(root).unwrap().flatten() {
            if entry.path().extension().and_then(|value| value.to_str()) != Some("rs")
                || entry.file_name() == "locale.rs"
            {
                continue;
            }
            let source = std::fs::read_to_string(entry.path()).unwrap();
            for marker in [
                "button(",
                "locale::tr(",
                " tr(",
                "TextInput::new(cx,",
                "TextInput::command(cx,",
            ] {
                for tail in source.split(marker).skip(1) {
                    let Some(literal) = tail.trim_start().strip_prefix('"') else {
                        continue;
                    };
                    let key = literal.split('"').next().unwrap();
                    assert!(
                        catalog.contains(&format!("\"{key}\" =>")),
                        "missing translation for {key} in {}",
                        entry.path().display()
                    );
                }
            }
            for tail in source.split(".child(").skip(1) {
                let Some(literal) = tail.trim_start().strip_prefix('"') else {
                    continue;
                };
                if let Some((key, after)) = literal.split_once('"')
                    && after.trim_start().starts_with([')', ','])
                {
                    assert!(
                        !key.chars().any(|c| c.is_ascii_alphabetic()),
                        "unlocalized interface text {key} in {}",
                        entry.path().display()
                    );
                }
            }
        }
        for key in [
            "Projects",
            "Worktrees",
            "Environment",
            "Updates",
            "Search index",
            "Review author",
            "Confirm clearing reviewed issue fields",
            "Commit selected hunk",
            "Stage hunk",
            "Unstage hunk",
            "Service command",
            "Commands",
            "Review send",
            "Manual step awaits approval",
            "Low · 1",
            "2 jobs",
            "3 jobs",
            "Absolute lldb-dap path",
            "Source in project",
            "Executable in project",
            "Breakpoint line",
            "Verify archive",
            "Create safety checkpoint",
            "Confirm restore this file",
        ] {
            assert_ne!(localized(key, Language::Korean), key);
            assert_ne!(localized(key, Language::Japanese), key);
            assert_ne!(localized(key, Language::Chinese), key);
        }
        for key in [
            "Trust & inspect Git",
            "Trust & diagnose Rust",
            "Trust & complete",
            "Trust & run Tree-sitter",
        ] {
            assert!(localized(key, Language::Korean).contains("신뢰"));
            assert!(localized(key, Language::Japanese).contains("信頼"));
            assert!(localized(key, Language::Chinese).contains("信任"));
        }
        assert!(localized("Confirm push", Language::Korean).contains("실행"));
        assert!(localized("Revert", Language::Japanese).contains("保存済み"));
    }
    #[::core::prelude::v1::test]
    fn locale_codes_and_fallback() {
        #[cfg(target_os = "macos")]
        use super::apple_languages;
        use super::{Language, from_environment, localized};
        assert_eq!(Language::from_code("ko_KR.UTF-8"), Some(Language::Korean));
        assert_eq!(Language::from_code("ja-JP"), Some(Language::Japanese));
        assert_eq!(Language::from_code("zh_Hans_CN"), Some(Language::Chinese));
        assert_eq!(Language::from_code("zh_TW"), None);
        assert_eq!(Language::from_code("zh-Hant-HK"), None);
        assert_eq!(Language::from_code("unknown"), None);
        assert_eq!(Language::Chinese.next(), Language::English);
        assert_eq!(localized("Files", Language::Korean), "파일");
        assert_eq!(localized("Files", Language::Japanese), "ファイル");
        assert_eq!(localized("Files", Language::Chinese), "文件");
        assert_eq!(localized("Unmapped", Language::Korean), "Unmapped");
        assert_eq!(localized("Save snapshot", Language::Chinese), "保存快照");
        assert_eq!(
            from_environment(|name| match name {
                "LANG" => Some("en_US.UTF-8".into()),
                "LANGUAGE" => Some("ko:en".into()),
                _ => None,
            }),
            Language::Korean
        );
        assert_eq!(
            from_environment(|name| match name {
                "LC_ALL" => Some("C".into()),
                "LANGUAGE" => Some("ko".into()),
                _ => None,
            }),
            Language::English
        );
        assert_eq!(
            from_environment(|name| (name == "LANGUAGE").then(|| "ko".into())),
            Language::English
        );
        #[cfg(target_os = "macos")]
        assert_eq!(
            apple_languages("(\n    \"ko-KR\",\n    \"en-US\"\n)"),
            Some(Language::Korean)
        );
    }

    #[::core::prelude::v1::test]
    fn preference_roundtrip_does_not_change_user_settings() {
        use super::{Language, read_choice, write_choice};
        use std::{
            fs,
            time::{SystemTime, UNIX_EPOCH},
        };
        let path = std::env::temp_dir().join(format!(
            "kitweft-locale-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let file = path.join("settings/language");
        assert!(read_choice(&file).is_none());
        write_choice(&file, Language::Japanese).unwrap();
        assert_eq!(read_choice(&file), Some(Language::Japanese));
        fs::write(&file, "bad-input").unwrap();
        assert_eq!(read_choice(&file), None);
        fs::write(&file, "\u{feff}ko").unwrap();
        assert_eq!(read_choice(&file), Some(Language::Korean));
        #[cfg(unix)]
        {
            let destination = path.join("elsewhere");
            fs::create_dir(&destination).unwrap();
            let linked = path.join("linked");
            std::os::unix::fs::symlink(&destination, &linked).unwrap();
            write_choice(&linked.join("language"), Language::Chinese).unwrap();
            assert_eq!(
                read_choice(&linked.join("language")),
                Some(Language::Chinese)
            );
            assert_eq!(
                fs::read_to_string(destination.join("language")).unwrap(),
                "zh"
            );
            let file_link = path.join("language-link");
            std::os::unix::fs::symlink(destination.join("language"), &file_link).unwrap();
            assert!(write_choice(&file_link, Language::English).is_err());
            assert!(file_link.is_symlink());
        }
        fs::remove_dir_all(path).unwrap();
    }
}
