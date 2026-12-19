// The native event loop needs a display and the main thread.
pub mod desktop {
    include!("../src/main.rs");

    pub fn check() {
        let no_git = std::env::var_os("KITWEFT_TEST_NO_GIT_ONLY").is_some();
        let guide = std::env::var_os("KITWEFT_TEST_GUIDE_ONLY").is_some();
        let root = if guide {
            std::env::temp_dir().join("orbit-notes")
        } else {
            std::env::temp_dir().join(format!("kitweft-window-{}", std::process::id()))
        };

        std::fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let path = root.join("example.txt");
        std::fs::write(&path, "Alpha\r\n한글\r\n").unwrap();
        if no_git {
            std::fs::create_dir(root.join(".git")).unwrap();
        } else {
            assert!(
                std::process::Command::new("git")
                    .arg("init")
                    .arg("-q")
                    .arg(&root)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        if guide {
            std::fs::remove_file(&path).unwrap();
            std::fs::create_dir(root.join("src")).unwrap();
            std::fs::write(
                root.join("Cargo.toml"),
                "[package]\nname = \"orbit-notes\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
            )
            .unwrap();
            std::fs::write(
                root.join("README.md"),
                "# Orbit Notes\n\nA tiny command-line notebook.\n\nRun with cargo run.\n",
            )
            .unwrap();
            std::fs::write(
                root.join("src/main.rs"),
                r#"use orbit_notes::Notebook;

fn main() {
    let mut notes = Notebook::default();
    notes.add("Draft release notes");
    notes.add("Review the search index");
    notes.add("Check keyboard shortcuts");

    for title in notes.search("review") {
        println!("• {title}");
    }
}
"#,
            )
            .unwrap();
            std::fs::write(
                root.join("src/lib.rs"),
                r#"#[derive(Default)]
pub struct Notebook {
    titles: Vec<String>,
}

impl Notebook {
    pub fn add(&mut self, title: &str) {
        self.titles.push(title.trim().to_owned());
    }

    pub fn search(&self, query: &str) -> Vec<&str> {
        let needle = query.to_lowercase();

        self.titles
            .iter()
            .filter(|title| title.to_lowercase().contains(&needle))
            .map(String::as_str)
            .collect()
    }
}
"#,
            )
            .unwrap();
            for args in [
                vec!["symbolic-ref", "HEAD", "refs/heads/main"],
                vec!["add", "."],
                vec![
                    "-c",
                    "user.name=Fixture",
                    "-c",
                    "user.email=fixture@local.invalid",
                    "-c",
                    "commit.gpgsign=false",
                    "-c",
                    "core.hooksPath=.git/no-hooks",
                    "commit",
                    "-qm",
                    "Initial notebook",
                ],
                vec!["switch", "-qc", "feature/search"],
            ] {
                assert!(
                    std::process::Command::new("git")
                        .current_dir(&root)
                        .args(args)
                        .status()
                        .unwrap()
                        .success()
                );
            }
            std::fs::OpenOptions::new().append(true).open(root.join("src/lib.rs")).and_then(|mut file|{
                use std::io::Write;
                file.write_all(b"\n#[test]\nfn search_ignores_case() {\n    let mut book = Notebook::default();\n    book.add(\"Release\");\n    assert_eq!(book.search(\"release\"), [\"Release\"]);\n}\n")
            }).unwrap();
        }
        let app = gpui_platform::application().with_quit_mode(QuitMode::LastWindowClosed);
        app.run(move |cx| {
            input::register_keys(cx);
            register_navigation(cx);
            shell::register(cx);
            let mut options=WindowOptions::default();
            if guide{
                options.window_bounds=Some(WindowBounds::Windowed(Bounds::centered(None,size(px(1280.),px(840.)),cx)));
                options.titlebar=Some(TitlebarOptions{title:Some("Kitweft".into()),..Default::default()});
            }
            let opening = cx.open_window(options, move |_, cx| {
                cx.new(|cx| Workspace::new(root, cx))
            });
            cx.spawn(async move |cx| {
                let handle = opening.await.unwrap();
                if guide {
                    for stage in 0..4 {
                        handle.update(cx,|s,w,cx|{
                            let lib=s.root.join("src/lib.rs");
                            let main=s.root.join("src/main.rs");
                            match stage{
                                0=>{
                                    s.open_file(s.root.join("README.md"),w,cx);
                                    s.open_file(main.clone(),w,cx);
                                    s.open_file(lib.clone(),w,cx);
                                    s.browse(s.root.join("src"),cx);
                                    assert_eq!(s.document.as_ref().unwrap().path(),lib);
                                }
                                1=>{
                                    s.toggle_palette(w,cx);
                                    s.commands.update(cx,|input,cx|input.set("#main.rs".into(),cx));
                                }
                                2=>{
                                    s.choose_first(w,cx);
                                    assert!(!s.palette_open && s.document.as_ref().unwrap().path()==main);
                                    assert!(s.buffers.iter().any(|b|b.document.path()==lib));
                                    s.split_document=Some(lib);
                                    cx.notify();
                                }
                                _=>{
                                    s.open_shell(w,cx);
                                    s.shells[0].update(cx,|tab,cx|{
                                        tab.input.update(cx,|input,cx|input.set("git status --short --branch".into(),cx));
                                        tab.send(w,cx);
                                    });
                                }
                            }
                        }).unwrap();
                        cx.background_executor().timer(std::time::Duration::from_millis(550)).await;
                        if stage==3{
                            handle.update(cx,|s,_,cx|assert!(s.shells[0].read(cx).output.analysis_excerpt().contains("src/lib.rs"))).unwrap();
                        }
                        println!("FRAME {stage}");
                        cx.background_executor().timer(std::time::Duration::from_millis(1100)).await;
                    }
                    handle.update(cx,|s,w,cx|{
                        s.close_shell(cx);
                        std::fs::remove_dir_all(&s.root).unwrap();
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                if let Some(archive)=std::env::var_os("KITWEFT_TEST_LOCAL_INSTALL_ONLY") {
                    let archive=std::path::PathBuf::from(archive);
                    let home=std::path::PathBuf::from(std::env::var_os("HOME").unwrap()).canonicalize().unwrap();
                    assert!(home.file_name().unwrap().to_string_lossy().ends_with("-KITWEFT_TEST_LOCAL_INSTALL_ONLY"));
                    assert_eq!(home,std::env::temp_dir().canonicalize().unwrap());
                    assert!(!home.join("KitweftPreview").exists());
                    handle.update(cx,|s,_,cx|s.show_tool(Pane::Updates,cx)).unwrap();
                    for step in 0..10 {
                        handle.update(cx,|s,_,cx|s.updates.update(cx,|p,cx|p.fixture_package(step,&home,&archive,cx))).unwrap();
                        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(40);
                        while handle.update(cx,|s,_,cx|s.updates.read(cx).busy()).unwrap() {
                            assert!(std::time::Instant::now()<deadline);
                            cx.background_executor().timer(std::time::Duration::from_millis(50)).await;
                        }
                        println!("INSTALL STEP {step}");
                        cx.background_executor().timer(std::time::Duration::from_millis(450)).await;
                    }
                    handle.update(cx,|s,w,_|{
                        std::fs::remove_dir_all(&s.root).unwrap();
                        println!("PASS isolated desktop install, cancel, stale settings, checkpoint, replace, rollback, receipt");
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                if std::env::var_os("KITWEFT_TEST_PROJECT_WINDOW_ONLY").is_some() {
                    let second = handle.update(cx,|s,_,cx|{
                        let second = s.root.join("second");
                        std::fs::create_dir(&second).unwrap();
                        s.providers.read(cx).home_draft().update(cx,|i,cx|i.set("private draft".into(),cx));
                        s.change_root(second.clone(),cx);
                        assert_ne!(s.root,second);
                        s.open_project_window(&second,cx);
                        second
                    }).unwrap();
                    let until=std::time::Instant::now()+std::time::Duration::from_secs(6);
                    let other=loop {
                        let other=handle.update(cx,|s,w,cx|{
                            assert_eq!(s.providers.read(cx).home_draft().read(cx).value(),"private draft");
                            cx.windows().into_iter().find(|h| h.window_id()!=w.window_handle().window_id())
                                .and_then(|h|h.downcast::<Workspace>())
                        }).unwrap();
                        if let Some(other)=other { break other; }
                        assert!(std::time::Instant::now()<until);
                        cx.background_executor().timer(std::time::Duration::from_millis(40)).await;
                    };
                    other.update(cx,|s,w,cx|{
                        assert_eq!(s.root,second);
                        let panel=s.providers.read(cx);
                        assert!(!panel.has_draft(cx) && !panel.reviewed(cx) && !panel.busy());
                        assert!(s.shells.is_empty() && s.agent.is_none());
                        w.remove_window();
                    }).unwrap();
                    handle.update(cx,|s,w,cx|{
                        assert_eq!(s.providers.read(cx).home_draft().read(cx).value(),"private draft");
                        std::fs::remove_dir_all(&s.root).unwrap();
                        w.remove_window();
                    }).unwrap();
                    println!("PASS independent project window preserves unsent draft without sharing it");
                    return;
                }
                if std::env::var_os("KITWEFT_TEST_HOME_REQUEST_ONLY").is_some() {
                    handle.update(cx,|s,_,cx|{
                        s.providers.update(cx,|p,cx|p.fixture_home_tools(cx));
                        assert!(!s.providers.read(cx).selectable(kitweft_core::adapters::Provider::Antigravity));
                        assert!(s.providers.read(cx).selectable(kitweft_core::adapters::Provider::Gemini));
                        assert!(!s.home_advanced);
                        s.show_tool(Pane::Files,cx);
                        assert!(s.simple_home());
                        s.home_advanced=true;
                        assert!(!s.simple_home());
                        s.home_advanced=false;
                        s.dock=Some(Pane::Providers);
                        assert!(!s.simple_home());
                        s.dock=None;
                        s.providers.read(cx).home_draft().update(cx,|i,cx|i.set("처음 쓰는 사람을 위한 소개글을 써 줘".into(),cx));
                    }).unwrap();
                    cx.background_executor().timer(std::time::Duration::from_millis(850)).await;
                    for _ in 0..2 {
                        handle.update(cx,|s,_,cx|{
                            s.show_tool(Pane::Files,cx);
                            s.review_home(cx);
                            assert!(s.pane==Pane::Files);
                            let panel=s.providers.read(cx);
                            assert!(panel.reviewed(cx));
                            assert_eq!(panel.home_draft().read(cx).value(),"처음 쓰는 사람을 위한 소개글을 써 줘");
                            assert!(!panel.busy());
                        }).unwrap();
                        cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
                    }
                    handle.update(cx,|s,_,cx|{
                        s.providers.update(cx,|p,cx|p.switch(kitweft_core::adapters::Provider::Gemini,cx));
                        assert!(!s.providers.read(cx).reviewed(cx));
                        let reopened=cx.new(|cx|providers::Providers::new(s.root.clone(),cx));
                        assert_eq!(reopened.read(cx).destination(cx),(kitweft_core::adapters::Provider::Gemini,String::new()));
                        assert!(!reopened.read(cx).has_draft(cx) && !reopened.read(cx).reviewed(cx));
                        let other=cx.new(|cx|providers::Providers::new(s.root.join("another"),cx));
                        assert_eq!(kitweft_core::layout::Program::Ai.load(&s.root.join("another")).unwrap(),"Automatic");
                        assert!(!other.read(cx).has_draft(cx) && !other.read(cx).reviewed(cx));
                        s.confirm_home(cx);
                        assert!(!s.providers.read(cx).busy() && s.pane==Pane::Files);
                        s.review_home(cx);
                        assert!(s.providers.read(cx).reviewed(cx));
                        s.providers.read(cx).home_draft().update(cx,|i,cx|i.set("Changed".into(),cx));
                        s.confirm_home(cx);
                        assert!(!s.providers.read(cx).busy() && s.pane==Pane::Files);
                        s.providers.update(cx,|p,cx|p.fixture_home_answer(cx));
                        s.mission.update(cx,|m,cx|m.fixture_home_interruption(cx));
                    }).unwrap();
                    cx.background_executor().timer(std::time::Duration::from_millis(800)).await;
                    handle.update(cx,|s,_,cx|{
                        s.show_tool(Pane::Control,cx);
                        assert!(s.pane == Pane::Control);
                        s.mission.update(cx,|m,cx|m.select_role(3,cx));
                    }).unwrap();
                    cx.background_executor().timer(std::time::Duration::from_millis(700)).await;
                    handle.update(cx,|s,w,cx|{
                        s.mission.update(cx,|m,cx|m.select_role(0,cx));
                        assert!(!s.mission.read(cx).busy());
                        assert_eq!(s.mission.read(cx).interruptions().len(),1);
                        assert_eq!(s.providers.read(cx).home_draft().read(cx).value(),"Changed");
                        std::fs::remove_dir_all(&s.root).unwrap();
                        println!("PASS home draft survives repeated review without sending");
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                if no_git {
                    let deadline=std::time::Instant::now()+std::time::Duration::from_secs(8);
                    while handle.update(cx,|s,_,_|s.folder_scan.is_some()).unwrap() {
                        assert!(std::time::Instant::now()<deadline);
                        cx.background_executor().timer(std::time::Duration::from_millis(30)).await;
                    }
                    cx.background_executor().timer(std::time::Duration::from_millis(750)).await;
                    handle.update(cx,|s,w,cx|{
                        assert!(s.git_missing && !s.git_available);
                        s.open_file(path.clone(),w,cx);
                        s.input.update(cx,|editor,cx|editor.replace_text_in_range(Some(0..5),"오프라인",w,cx));
                        s.save(cx);
                        assert_eq!(std::fs::read_to_string(&path).unwrap(),"오프라인\r\n한글\r\n");
                        s.close_active(w,cx);
                        s.open_file(path.clone(),w,cx);
                        assert_eq!(s.input.read(cx).value(),"오프라인\r\n한글\r\n");
                        std::fs::remove_dir_all(&s.root).unwrap();
                        println!("PASS missing Git preserves Korean editing and save");
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                if std::env::var_os("KITWEFT_TEST_EDITOR_POLICY_ONLY").is_some(){
                    use kitweft_core::policy::Action;
                    let home=std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
                    assert_eq!(home.file_name().unwrap(),"kw-editor-policy-home");
                    handle.update(cx,|s,w,cx|{
                        s.open_file(path.clone(),w,cx);
                        s.input.update(cx,|editor,cx|editor.replace_text_in_range(Some(0..5),"한글 초안",w,cx));
                        s.permissions.update(cx,|p,cx|p.fixture_editor_toggle(Action::EditorWrite,cx));
                        s.save(cx);
                        assert_eq!(std::fs::read_to_string(&path).unwrap(),"Alpha\r\n한글\r\n");
                        assert_eq!(s.input.read(cx).value(),"한글 초안\r\n한글\r\n");
                        assert!(!s.can_leave(cx));
                        s.permissions.update(cx,|p,cx|p.fixture_editor_toggle(Action::EditorWrite,cx));
                        s.save(cx);
                        assert_eq!(std::fs::read_to_string(&path).unwrap(),"한글 초안\r\n한글\r\n");
                        let other=s.root.join("other.txt");
                        std::fs::write(&other,"another document").unwrap();
                        s.permissions.update(cx,|p,cx|p.fixture_editor_toggle(Action::EditorRead,cx));
                        s.open_file(other.clone(),w,cx);
                        assert_eq!(s.document.as_ref().unwrap().path(),path);
                        s.permissions.update(cx,|p,cx|p.fixture_editor_toggle(Action::EditorRead,cx));
                        s.open_file(other.clone(),w,cx);
                        assert_eq!(s.document.as_ref().unwrap().path(),other);
                        std::fs::remove_dir_all(&s.root).unwrap();
                        println!("PASS confirmed read/write toggles preserve Korean draft and original bytes");
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                #[cfg(target_os="macos")]
                if std::env::var_os("KITWEFT_TEST_PROGRAMS_ONLY").is_some(){
                    let home=std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
                    assert_eq!(home.file_name().unwrap(),"kw-program-test-home");
                    let bin=std::env::split_paths(&std::env::var_os("PATH").unwrap()).next().unwrap();
                    assert!(bin.is_absolute());
                    for name in ["cursor","codium"]{
                        assert_eq!(std::fs::read_to_string(bin.join(name)).unwrap(),include_str!("fixtures/editor-goto"));
                    }
                    handle.update(cx,|s,w,cx|{
                        s.show_tool(Pane::IdeBridge,cx);
                        s.ide_bridge.update(cx,|panel,cx|panel.fixture_programs(0,cx));
                        s.open_shell(w,cx);
                        assert_eq!(s.shells[0].read(cx).shell_name,"bash");
                        s.ide_bridge.update(cx,|panel,cx|panel.fixture_programs(1,cx));
                        s.open_shell(w,cx);
                        assert_eq!(s.shells[1].read(cx).shell_name,"zsh");
                        assert_eq!(s.shells[0].read(cx).shell_name,"bash");
                        for (idx,cmd) in ["test -n \"$BASH_VERSION\" && echo yes > bash.txt","test -n \"$ZSH_VERSION\" && echo yes > zsh.txt"].into_iter().enumerate(){
                            s.shells[idx].update(cx,|tab,cx|{
                                tab.input.update(cx,|f,cx|f.set(cmd.into(),cx));
                                tab.send(w,cx);
                            });
                        }
                    }).unwrap();
                    let until=std::time::Instant::now()+std::time::Duration::from_secs(6);
                    while handle.update(cx,|s,_,_|!s.root.join("bash.txt").exists()||!s.root.join("zsh.txt").exists()||!home.join("goto.txt").exists()).unwrap(){
                        assert!(std::time::Instant::now()<until);
                        cx.background_executor().timer(std::time::Duration::from_millis(50)).await;
                    }
                    handle.update(cx,|s,w,cx|{
                        assert_eq!(std::fs::read_to_string(home.join("goto.txt")).unwrap().trim(),format!("{}:2:1",path.display()));
                        s.close_shell(cx);
                        s.close_shell(cx);
                        std::fs::remove_dir_all(&s.root).unwrap();
                        println!("PASS persisted editor selection, stale launch review, cursor arguments and simultaneous bash/zsh shells");
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                if std::env::var_os("KITWEFT_TEST_KEYS_ONLY").is_some(){
                    let home=std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
                    assert_eq!(home.file_name().unwrap(),"kitweft-keys-test-home");
                    handle.update(cx,|s,w,cx|w.focus(&s.focus,cx)).unwrap();
                    cx.background_executor().timer(std::time::Duration::from_millis(200)).await;
                    let mut first=None;
                    for (i,key) in ["tab","tab","shift-tab"].into_iter().enumerate(){
                        handle.update(cx,|_,w,cx|w.defer(cx,move|w,cx|{w.dispatch_keystroke(Keystroke::parse(key).unwrap(),cx);})).unwrap();
                        cx.background_executor().timer(std::time::Duration::from_millis(100)).await;
                        handle.update(cx,|s,w,cx|{
                            assert!(!s.focus.is_focused(w),"Tab failed to leave the workspace container");
                            if i==0{first=w.focused(cx);}
                            let start=first.as_ref().unwrap();
                            assert_eq!(start.is_focused(w),i!=1);
                            assert!(s.shells.is_empty() && s.agent.is_none());
                        }).unwrap();
                    }
                    for expanded in [true,false]{
                        handle.update(cx,|_,w,cx|w.defer(cx,|w,cx|{
                            let key=Keystroke::parse("enter").unwrap();
                            w.dispatch_keystroke(key.clone(),cx);
                            w.dispatch_event(KeyUpEvent{keystroke:key}.to_platform_input(),cx);
                        })).unwrap();
                        cx.background_executor().timer(std::time::Duration::from_millis(130)).await;
                        handle.update(cx,|s,_,_|assert_eq!(s.full_path,expanded)).unwrap();
                    }
                    for _ in 0..2{
                        handle.update(cx,|_,w,cx|w.defer(cx,|w,cx|{w.dispatch_keystroke(Keystroke::parse("tab").unwrap(),cx);})).unwrap();
                        cx.background_executor().timer(std::time::Duration::from_millis(100)).await;
                    }
                    handle.update(cx,|_,w,cx|w.defer(cx,|w,cx|{
                        let key=Keystroke::parse("enter").unwrap();
                        w.dispatch_keystroke(key.clone(),cx);
                        w.dispatch_event(KeyUpEvent{keystroke:key}.to_platform_input(),cx);
                    })).unwrap();
                    cx.background_executor().timer(std::time::Duration::from_millis(160)).await;
                    handle.update(cx,|s,w,cx|{
                        assert!(s.show_services && s.service_command.focus_handle(cx).is_focused(w));
                        assert!(s.shells.is_empty() && s.agent.is_none());
                        println!("PASS keyboard activates Services and focuses command input without executing");
                    }).unwrap();
                    for key in ["tab","shift-tab"]{
                        handle.update(cx,|_,w,cx|w.defer(cx,move|w,cx|{w.dispatch_keystroke(Keystroke::parse(key).unwrap(),cx);})).unwrap();
                        cx.background_executor().timer(std::time::Duration::from_millis(100)).await;
                        handle.update(cx,|s,w,cx|{
                            assert_eq!(s.service_command.focus_handle(cx).is_focused(w),key=="shift-tab");
                            assert!(s.shells.is_empty() && s.service_command.read(cx).value().is_empty());
                        }).unwrap();
                    }
                    println!("PASS Tab leaves command input, Shift-Tab restores focus without typing");
                    for (code,label) in [("ko","프로젝트"),("ja","プロジェクト"),("zh","项目"),("en","Projects")]{
                        handle.update(cx,|_,_,cx|{
                            locale::cycle().unwrap();
                            assert_eq!(locale::tr("Projects"),label);
                            assert_eq!(std::fs::read_to_string(home.join(".kitweft/language")).unwrap(),code);
                            cx.refresh_windows();
                        }).unwrap();
                        cx.background_executor().timer(std::time::Duration::from_millis(90)).await;
                        for key in [if cfg!(target_os="macos"){"cmd-k"}else{"ctrl-k"},"escape"]{
                            handle.update(cx,|_,w,cx|w.defer(cx,move|w,cx|{w.dispatch_keystroke(Keystroke::parse(key).unwrap(),cx);})).unwrap();
                            cx.background_executor().timer(std::time::Duration::from_millis(100)).await;
                            handle.update(cx,|s,w,cx|{
                                assert_eq!(s.palette_open,key!="escape","{code} · {key}");
                                if s.palette_open {
                                    assert!(s.commands.focus_handle(cx).is_focused(w));
                                    s.commands.update(cx,|f,cx|f.set(label.into(),cx));
                                }else{
                                    assert!(s.service_command.focus_handle(cx).is_focused(w));
                                }
                                assert!(s.shells.is_empty() && s.agent.is_none());
                            }).unwrap();
                        }
                        println!("PASS {code} command shortcut, Escape and input focus restoration");
                    }
                    handle.update(cx,|s,w,_|{
                        println!("PASS Tab, next, Shift-Tab, four saved UI languages and no launches");
                        std::fs::remove_dir_all(&s.root).unwrap();
                        w.remove_window();
                    }).unwrap();
                    return;
                }

                handle
                    .update(cx, |s, w, cx| {
                        launcher::Entry::Search.open(s, w, cx);
                        assert!(s.searching && s.document.is_none());
                        s.query.update(cx, |q, cx| q.set("한글".into(), cx));
                        s.search_project(false, cx);
                    })
                    .unwrap();
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
                while handle.update(cx, |s, _, _| s.finding).unwrap() {
                    assert!(std::time::Instant::now() < deadline);
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(25))
                        .await;
                }
                let only = std::env::var_os("KITWEFT_TEST_LAUNCHER_ONLY").is_some();
                handle
                    .update(cx, |s, w, cx| {
                        assert_eq!(s.matches.len(), 1, "{}", s.notice);
                        assert_eq!(s.matches[0].path, path);
                        assert_eq!(s.matches[0].line, 2);
                        s.toggle_search(w, cx);
                        assert!(!s.searching);
                        println!("PASS launcher search without an open document");
                        if only {
                            std::fs::remove_dir_all(&s.root).unwrap();
                            w.remove_window();
                        }
                    })
                    .unwrap();
                if only {
                    return;
                }

                #[cfg(unix)]
                if std::env::var_os("KITWEFT_TEST_DIAGNOSTIC_ONLY").is_some(){
                    handle.update(cx,|s,w,cx|{
                        let tab=shell::Shell::launch(&s.root,Some("printf x >> attempts; echo EADDRINUSE; exit 9".into()),w,cx).unwrap();
                        s.watch_session(&tab,cx);
                        s.shells.push(tab);
                    }).unwrap();
                    let until=std::time::Instant::now()+std::time::Duration::from_secs(6);
                    while handle.update(cx,|s,_,cx|s.shells[0].read(cx).running()).unwrap(){
                        assert!(std::time::Instant::now()<until);
                        cx.background_executor().timer(std::time::Duration::from_millis(30)).await;
                    }
                    handle.update(cx,|s,_,cx|s.shells[0].update(cx,|tab,cx|tab.fixture_diagnostic(cx))).unwrap();
                    cx.background_executor().timer(std::time::Duration::from_millis(150)).await;
                    handle.update(cx,|s,w,cx|{
                        assert!(s.pane==Pane::Monitor,"{}",s.notice);
                        assert!(s.agent.is_none() && s.providers.read(cx).running_provider().is_none());
                        assert_eq!(s.shells.len(),1);
                        assert_eq!(std::fs::read_to_string(s.root.join("attempts")).unwrap(),"x");
                        std::fs::remove_dir_all(&s.root).unwrap();
                        println!("PASS failed terminal diagnostic opens process monitor with no replay or AI send");
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                #[cfg(target_os="macos")]
                if std::env::var_os("KITWEFT_TEST_BUILTINS_ONLY").is_some(){
                    handle.update(cx,|s,_,cx|s.show_tool(Pane::Extensions,cx)).unwrap();
                    for step in 0..=4 {
                        handle.update(cx,|s,_,cx|s.extensions.update(cx,|p,cx|p.fixture_builtins(step,cx))).unwrap();
                        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(23);
                        while handle.update(cx,|s,_,cx|s.extensions.read(cx).busy()).unwrap(){
                            assert!(std::time::Instant::now()<deadline);
                            cx.background_executor().timer(std::time::Duration::from_millis(40)).await;
                        }
                    }
                    handle.update(cx,|s,w,_|{
                        std::fs::remove_dir_all(&s.root).unwrap();
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                #[cfg(unix)]
                if std::env::var_os("KITWEFT_TEST_AUTHOR_ONLY").is_some(){
                    let brief=handle.update(cx,|s,_,cx|{
                        s.show_tool(Pane::Extensions,cx);
                        s.extensions.update(cx,|p,cx|p.fixture_author(0,cx))
                    }).unwrap();
                    cx.background_executor().timer(std::time::Duration::from_millis(150)).await;
                    for step in [0,3,4]{
                        handle.update(cx,|s,_,cx|s.providers.update(cx,|p,cx|p.fixture_adapter(&brief,step,cx))).unwrap();
                        cx.background_executor().timer(std::time::Duration::from_millis(80)).await;
                    }
                    handle.update(cx,|s,_,cx|{
                        assert!(s.pane==Pane::Providers);
                        s.providers.update(cx,|p,cx|p.fixture_adapter(&brief,1,cx));
                        s.providers.update(cx,|p,cx|p.fixture_adapter(&brief,2,cx));
                    }).unwrap();
                    cx.background_executor().timer(std::time::Duration::from_millis(150)).await;
                    handle.update(cx,|s,_,cx|{
                        assert!(s.pane==Pane::Extensions);
                        s.extensions.update(cx,|p,cx|p.fixture_author(1,cx));
                    }).unwrap();
                    let deadline=std::time::Instant::now()+std::time::Duration::from_secs(8);
                    while handle.update(cx,|s,_,cx|s.extensions.read(cx).busy()).unwrap(){
                        assert!(std::time::Instant::now()<deadline);
                        cx.background_executor().timer(std::time::Duration::from_millis(40)).await;
                    }
                    handle.update(cx,|s,w,cx|{
                        s.extensions.update(cx,|p,cx|p.fixture_author(2,cx));
                        assert!(!s.providers.read(cx).busy() && s.agent.is_none());
                        std::fs::remove_dir_all(s.root.with_extension("tools")).unwrap();
                        std::fs::remove_dir_all(&s.root).unwrap();
                        println!("PASS reviewed adapter preview with simulated model reply, no network, registration or execution");
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                #[cfg(unix)]
                if std::env::var_os("KITWEFT_TEST_QUOTA_ONLY").is_some(){
                    let home=std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
                    assert_eq!(home.file_name().unwrap(),"kitweft-quota-test-home");
                    let bin=std::env::split_paths(&std::env::var_os("PATH").unwrap()).next().unwrap().join("claude");
                    assert!(bin.is_absolute() && bin.is_file());
                    assert_eq!(std::fs::read_to_string(&bin).unwrap(),include_str!("fixtures/quota-claude"));
                    for request in ["reject","warn","unknown"]{
                        handle.update(cx,|s,_,cx|{
                            assert!(!bin.canonicalize().unwrap().starts_with(&s.root));
                            s.show_tool(Pane::Providers,cx);
                            s.providers.update(cx,|p,cx|p.fixture_quota(request,cx));
                        }).unwrap();
                        let until=std::time::Instant::now()+std::time::Duration::from_secs(8);
                        while handle.update(cx,|s,_,cx|s.providers.read(cx).busy()).unwrap(){
                            assert!(std::time::Instant::now()<until);
                            cx.background_executor().timer(std::time::Duration::from_millis(30)).await;
                        }
                        handle.update(cx,|s,_,cx|{
                            s.show_tool(Pane::Usage,cx);
                            s.usage.read(cx).fixture_quota(request);
                            if request=="reject"{
                                s.mission.update(cx,|m,cx|m.fixture_rejected_role(cx));
                            }
                        }).unwrap();
                    }
                    let codex=bin.with_file_name("codex");
                    assert_eq!(std::fs::read_to_string(&codex).unwrap(),include_str!("fixtures/quota-codex"));
                    handle.update(cx,|s,_,cx|{
                        assert!(!codex.canonicalize().unwrap().starts_with(&s.root));
                        s.toggle_agent(cx);
                    }).unwrap();
                    for stage in 0..2{
                        let until=std::time::Instant::now()+std::time::Duration::from_secs(8);
                        while handle.update(cx,|s,_,cx|s.agent.as_ref().unwrap().read(cx).busy()).unwrap(){
                            assert!(std::time::Instant::now()<until);
                            cx.background_executor().timer(std::time::Duration::from_millis(40)).await;
                        }
                        handle.update(cx,|s,_,cx|{
                            let agent=s.agent.as_ref().unwrap();
                            if stage==0{agent.update(cx,|a,_|a.fixture_read_limit());}
                            else{
                                assert!(agent.read(cx).quota().unwrap().reached());
                                s.mission.update(cx,|m,cx|m.fixture_codex_limit(cx));
                                assert_eq!(std::fs::read_to_string(home.join("codex-launches")).unwrap(),"started\n");
                                println!("PASS Codex role blocked, alternative rechecks budget and invalidates old review");
                            }
                        }).unwrap();
                    }
                    handle.update(cx,|s,w,_|{
                        std::fs::remove_dir_all(&s.root).unwrap();
                        println!("PASS Claude limit rejection, warning, recommendation and missing-event reset");
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                #[cfg(unix)]
                if std::env::var_os("KITWEFT_TEST_LIBRARY_ONLY").is_some(){
                    let home=std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
                    assert_eq!(home.file_name().unwrap(),"kitweft-library-test-home");
                    let bin=std::env::split_paths(&std::env::var_os("PATH").unwrap()).next().unwrap().join("gh");
                    assert_eq!(std::fs::read_to_string(&bin).unwrap(),include_str!("fixtures/library-gh"));
                    handle.update(cx,|s,_,cx|s.show_tool(Pane::Inventory,cx)).unwrap();
                    for step in 0..=1 {
                        handle.update(cx,|s,_,cx|s.inventory.update(cx,|p,cx|p.fixture_github(step,cx))).unwrap();
                        let until=std::time::Instant::now()+std::time::Duration::from_secs(8);
                        while handle.update(cx,|s,_,cx|s.inventory.read(cx).busy()).unwrap(){
                            assert!(std::time::Instant::now()<until);
                            cx.background_executor().timer(std::time::Duration::from_millis(30)).await;
                        }
                    }
                    handle.update(cx,|s,w,_|{
                        for request in ["commit","tree","blob"]{assert!(home.join(request).is_dir());}
                        std::fs::remove_dir_all(&s.root).unwrap();
                        println!("PASS pinned Markdown preview, changed role refusal, verified tree and local install");
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                if std::env::var_os("KITWEFT_TEST_HARNESS_PIN_ONLY").is_some(){
                    let home=std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
                    assert_eq!(home.file_name().unwrap(),"kitweft-pin-test-home");
                    handle.update(cx,|s,_,cx|s.show_tool(Pane::Inventory,cx)).unwrap();
                    for step in 0..=6 {
                        handle.update(cx,|s,_,cx|s.inventory.update(cx,|panel,cx|panel.fixture_pin(step,cx))).unwrap();
                        let until=std::time::Instant::now()+std::time::Duration::from_secs(8);
                        while handle.update(cx,|s,_,cx|s.inventory.read(cx).busy()).unwrap(){
                            assert!(std::time::Instant::now()<until);
                            cx.background_executor().timer(std::time::Duration::from_millis(30)).await;
                        }
                    }
                    handle.update(cx,|s,w,_|{
                        println!("PASS pin preview, stale selection refusal, export, import and undo");
                        std::fs::remove_dir_all(&s.root).unwrap();
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                if std::env::var_os("KITWEFT_TEST_SUPERVISOR_ONLY").is_some(){
                    use kitweft_core::{profiles::Store,supervisor::{self,RunLease}};
                    let home=std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
                    assert_eq!(home.file_name().unwrap(),"kitweft-return-test-home");
                    let root=path.parent().unwrap();
                    let store=Store::open(root).unwrap();
                    store.save("sample","fixture-never-executed",None).unwrap();
                    let dir=supervisor::local_dir().unwrap();
                    let lease=RunLease::begin_at(&dir,root,"fixture-never-executed").unwrap();
                    let old=lease.state().id.clone();
                    handle.update(cx,|s,_,cx|s.show_tool(Pane::Recovery,cx)).unwrap();
                    let until=std::time::Instant::now()+std::time::Duration::from_secs(5);
                    while handle.update(cx,|s,_,_|s.supervisors.is_none()).unwrap(){
                        assert!(std::time::Instant::now()<until);
                        cx.background_executor().timer(std::time::Duration::from_millis(25)).await;
                    }
                    cx.background_executor().timer(std::time::Duration::from_millis(100)).await;
                    handle.update(cx,|s,_,_|{
                        let runs=&s.supervisors.as_ref().unwrap().as_ref().unwrap().runs;
                        assert_eq!(runs.len(),1);
                        assert_eq!(runs[0].0.id,old);
                        assert_eq!(runs[0].1,["sample"]);
                    }).unwrap();
                    drop(lease);
                    let mut new=RunLease::begin_at(&dir,root,"fixture-never-executed").unwrap();
                    handle.update(cx,|s,w,cx|{
                        s.service_profiles.update(cx,|p,cx|{
                            assert!(p.recover_supervisor("sample",&old,cx).is_err());
                            assert!(!p.busy(cx));
                            p.recover_supervisor("sample",&new.state().id,cx).unwrap();
                            assert!(p.busy(cx));
                        });
                        assert!(s.shells.is_empty() && !new.tick().unwrap());
                        println!("PASS background discovery, stale run rejection and profile review without restart");
                        w.remove_window();
                    }).unwrap();
                    drop(new);
                    std::fs::remove_dir_all(root).unwrap();
                    return;
                }
                if std::env::var_os("KITWEFT_TEST_USAGE_ROLE_ONLY").is_some() {
                    let home=std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
                    assert_eq!(home.file_name().unwrap(),"kitweft-role-test-home");
                    assert!(!home.join(".kitweft/usage.sqlite").exists());
                    handle.update(cx,|s,_,cx|{
                        s.show_tool(Pane::Usage,cx);
                        s.usage.update(cx,|panel,cx|panel.fixture_role_filter(cx));
                    }).unwrap();
                    let mut labels=std::collections::HashSet::new();
                    for _ in 0..4 {
                        cx.background_executor().timer(std::time::Duration::from_millis(120)).await;
                        handle.update(cx,|s,_,cx|{
                            let label=s.usage.read(cx).fixture_budget_label();
                            assert!(labels.insert(label));
                            locale::cycle().unwrap();
                            cx.refresh_windows();
                        }).unwrap();
                    }
                    println!("PASS four live budget translations with stable provider and totals");
                    cx.background_executor().timer(std::time::Duration::from_millis(150)).await;
                    handle.update(cx,|s,w,_|{
                        assert!(s.shells.is_empty());
                        println!("PASS role expertise, difficulty, cost filter and budget exhaustion");
                        std::fs::remove_dir_all(&s.root).unwrap();
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                if std::env::var_os("KITWEFT_TEST_SSH_ONLY").is_some(){
                    handle.update(cx,|s,_,cx|{
                        s.show_tool(Pane::Shared,cx);
                        s.shared.update(cx,|p,cx|p.fixture_ssh_stale_target(cx));
                    }).unwrap();
                    cx.background_executor().timer(std::time::Duration::from_millis(120)).await;
                    handle.update(cx,|s,_,_|{
                        assert!(!s.resolving && s.shells.is_empty());
                    }).unwrap();
                    let listener=std::net::TcpListener::bind(("127.0.0.1",0)).unwrap();
                    listener.set_nonblocking(true).unwrap();
                    let port=listener.local_addr().unwrap().port();
                    handle.update(cx,|s,_,cx|{
                        s.shared.update(cx,|p,cx|p.fixture_ssh_connect(port,cx));
                    }).unwrap();
                    let deadline=std::time::Instant::now()+std::time::Duration::from_secs(10);
                    let mut stream=loop{
                        match listener.accept(){
                            Ok((socket,_))=>break socket,
                            Err(e) if e.kind()==std::io::ErrorKind::WouldBlock=>{},
                            Err(e)=>panic!("{e}"),
                        }
                        assert!(std::time::Instant::now()<deadline);
                        cx.background_executor().timer(std::time::Duration::from_millis(30)).await;
                    };
                    stream.set_nonblocking(false).unwrap();
                    stream.set_read_timeout(Some(std::time::Duration::from_secs(2))).unwrap();
                    let mut banner=[0;8];
                    std::io::Read::read_exact(&mut stream,&mut banner).unwrap();
                    assert_eq!(&banner,b"SSH-2.0-");
                    handle.update(cx,|s,_,cx|{
                        assert_eq!(s.shells.len(),1);
                        let tab=s.shells[0].read(cx);
                        assert!(tab.remote.as_ref().unwrap().contains("fixture@127.0.0.1"));
                        assert!(tab.running() && !tab.can_broadcast());
                        s.shared.update(cx,|p,cx|p.fixture_ssh_connect(port,cx));
                    }).unwrap();
                    drop(stream);
                    while handle.update(cx,|s,_,cx|s.shells[0].read(cx).running()).unwrap(){
                        assert!(std::time::Instant::now()<deadline);
                        cx.background_executor().timer(std::time::Duration::from_millis(30)).await;
                    }
                    assert_eq!(listener.accept().unwrap_err().kind(),std::io::ErrorKind::WouldBlock);
                    handle.update(cx,|s,w,cx|{
                        assert_eq!(s.shells.len(),1);
                        assert!(s.shells[0].read(cx).summary().contains("Exited"));
                        std::fs::remove_dir_all(&s.root).unwrap();
                        println!("PASS SSH target changed after review, no connection opened");
                        println!("PASS OpenSSH loopback disconnect before authentication, no broadcast or duplicate connection");
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                #[cfg(unix)]
                if std::env::var_os("KITWEFT_TEST_COMMAND_DRAFT_ONLY").is_some(){
                    handle.update(cx,|s,w,cx|{
                        std::fs::write(s.root.join("Cargo.toml"),"").unwrap();
                        s.open_shell(w,cx);
                        s.shells[0].update(cx,|tab,cx|tab.fixture_command_draft(w,cx));
                    }).unwrap();
                    cx.background_executor().timer(std::time::Duration::from_millis(300)).await;
                    handle.update(cx,|s,w,cx|{
                        let output=s.shells[0].read(cx).output.analysis_excerpt();
                        assert!(!output.contains("cargo check") && !output.contains("pwd") && !s.root.join("should-not-run").exists(),"{output}");
                        use kitweft_core::policy::{Rules,Action};
                        let denied=Rules::load(&s.root).unwrap().toggle(Action::Shell).unwrap();
                        s.shells[0].update(cx,|tab,cx|{
                            tab.send(w,cx);
                            assert_eq!(tab.input.read(cx).value(),"pwd");
                            assert!(tab.send_broadcast("touch should-not-run",cx).is_err());
                        });
                        denied.toggle(Action::Shell).unwrap();
                        s.shells[0].update(cx,|tab,cx|tab.send(w,cx));
                    }).unwrap();
                    let deadline=std::time::Instant::now()+std::time::Duration::from_secs(4);
                    while handle.update(cx,|s,_,cx|!s.shells[0].read(cx).output.analysis_excerpt().contains(s.root.file_name().unwrap().to_str().unwrap())).unwrap(){
                        assert!(std::time::Instant::now()<deadline);
                        cx.background_executor().timer(std::time::Duration::from_millis(40)).await;
                    }
                    handle.update(cx,|s,w,cx|{
                        assert!(!s.root.join("should-not-run").exists());
                        s.close_shell(cx);
                        std::fs::remove_dir_all(&s.root).unwrap();
                        println!("PASS Korean command draft, revoked input and broadcast, explicit send after restoration");
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                if std::env::var_os("KITWEFT_TEST_SWITCH_SEND_ONLY").is_some(){
                    handle.update(cx,|s,w,cx|{
                        for _ in 0..3{s.open_shell(w,cx);}
                        assert_eq!(s.shells.len(),3);
                        s.split_shell=Some(s.shells[0].entity_id());
                        s.sync_shell_split(cx);
                        let field=s.shells[0].read(cx).input.clone();
                        field.update(cx,|f,cx|f.set("printf keep-draft".into(),cx));
                        w.focus(&field.focus_handle(cx),cx);
                        s.broadcast_selected=s.shells.iter().map(Entity::entity_id).collect();
                        s.preview_broadcast(w,cx);
                        assert_eq!(s.broadcast_preview.as_ref().unwrap().2,s.shells[0].entity_id());
                        let pid=s.shells[1].read(cx).pid;
                        s.fixture_jump(&format!("#PID {pid}"),w,cx);
                        assert_eq!(s.active_shell,Some(1));
                        assert!(s.broadcast_preview.is_none());
                        assert_eq!(field.read(cx).value(),"printf keep-draft");
                        assert!(s.shells[1].read(cx).input.focus_handle(cx).is_focused(w));
                        s.confirm_broadcast(cx);
                    }).unwrap();
                    cx.background_executor().timer(std::time::Duration::from_millis(300)).await;
                    handle.update(cx,|s,w,cx|{
                        assert!(s.shells.iter().all(|tab|!tab.read(cx).output.analysis_excerpt().contains("keep-draft")));
                        for tab in &s.shells {tab.update(cx,|t,cx|t.stop(cx));}
                        std::fs::remove_dir_all(&s.root).unwrap();
                        println!("PASS switching split terminal invalidates broadcast and preserves unsent draft");
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                #[cfg(unix)]
                if std::env::var_os("KITWEFT_TEST_PR_PAIR_ONLY").is_some(){
                    let bin=std::env::split_paths(&std::env::var_os("PATH").unwrap()).next().unwrap().join("gh");
                    assert_eq!(std::fs::read_to_string(&bin).unwrap(),include_str!("fixtures/pr-pair-gh"));
                    handle.update(cx,|s,_,cx|{
                        assert!(std::process::Command::new("git").current_dir(&s.root).args(["remote","add","origin","https://github.com/fixture/pair.git"]).status().unwrap().success());
                        s.show_tool(Pane::Remote,cx);
                    }).unwrap();
                    for step in 0..4{
                        handle.update(cx,|s,_,cx|{
                            assert!(!s.remotes.read(cx).busy());
                            s.remotes.update(cx,|r,cx|r.fixture_pair(step,cx));
                        }).unwrap();
                        for _ in 0..100{
                            cx.background_executor().timer(std::time::Duration::from_millis(50)).await;
                            if handle.update(cx,|s,_,cx|!s.remotes.read(cx).busy()).unwrap(){break}
                        }
                    }
                    handle.update(cx,|s,w,_|{
                        std::fs::remove_dir_all(&s.root).unwrap();
                        println!("PASS native PR comparison, closed PR and changed input");
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                #[cfg(unix)]
                if std::env::var_os("KITWEFT_TEST_CODEX_NOTE_ONLY").is_some(){
                    let home=std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
                    assert_eq!(home.file_name().unwrap(),"kw-codex-note-home");
                    let exe=std::env::split_paths(&std::env::var_os("PATH").unwrap()).next().unwrap().join("codex");
                    assert!(exe.is_absolute() && exe.is_file());
                    assert_eq!(std::fs::read_to_string(&exe).unwrap(),include_str!("fixtures/handoff-codex"));
                    handle.update(cx,|s,_,cx|{
                        assert!(!exe.canonicalize().unwrap().starts_with(&s.root));
                        std::fs::write(home.join("project"),s.root.to_str().unwrap()).unwrap();
                        s.toggle_agent(cx);
                    }).unwrap();
                    for step in 0..2{
                        let until=std::time::Instant::now()+std::time::Duration::from_secs(5);
                        while handle.update(cx,|s,_,cx|s.agent.as_ref().unwrap().read(cx).busy()).unwrap(){
                            assert!(std::time::Instant::now()<until);
                            cx.background_executor().timer(std::time::Duration::from_millis(50)).await;
                        }
                        handle.update(cx,|s,_,cx|s.agent.as_ref().unwrap().update(cx,|a,cx|a.fixture_handoff(step,cx))).unwrap();
                    }
                    handle.update(cx,|s,w,cx|{
                        assert!(s.pane==Pane::Memory && !s.show_agent && !home.join("unexpected").exists());
                        s.memory.read(cx).fixture_codex_note(cx);
                        std::fs::remove_dir_all(&s.root).unwrap();
                        println!("PASS Codex history response to scoped draft without user prompt, write or generation");
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                if std::env::var_os("KITWEFT_TEST_ANSWER_ONLY").is_some(){
                    let home=std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
                    assert_eq!(home.file_name().unwrap(),"kw-answer-test-home");
                    for step in 0..5{
                        handle.update(cx,|s,_,cx|{
                            match step{
                                0=>s.show_tool(Pane::Providers,cx),
                                1=>assert!(s.pane==Pane::Memory && s.memory.read(cx).busy(cx)),
                                2=>{
                                    s.memory.update(cx,|m,cx|m.fixture_answer(0,cx));
                                    s.show_tool(Pane::Providers,cx);
                                }
                                3=>assert!(s.pane==Pane::Providers && !s.memory.read(cx).busy(cx)),
                                _=>assert!(s.pane==Pane::Providers),
                            }
                            s.providers.update(cx,|p,cx|p.fixture_handoff(step,cx));
                        }).unwrap();
                        cx.background_executor().timer(std::time::Duration::from_millis(70)).await;
                        if step==3{
                            handle.update(cx,|s,_,cx|{
                                assert!(s.pane==Pane::Memory);
                                s.memory.update(cx,|m,cx|m.fixture_answer(1,cx));
                            }).unwrap();
                        }
                    }
                    handle.update(cx,|s,w,_|{
                        std::fs::remove_dir_all(&s.root).unwrap();
                        println!("PASS selected response, busy draft refusal, discard, secret refusal and editable note to unsent prompt");
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                if std::env::var_os("KITWEFT_TEST_FEEDBACK_ONLY").is_some(){
                    handle.update(cx,|s,_,cx|{
                        for args in [vec!["add","example.txt"],vec!["-c","user.name=Test","-c","user.email=test@local.invalid","commit","-qm","base"]]{
                            assert!(std::process::Command::new("git").current_dir(&s.root).args(args).status().unwrap().success());
                        }
                        std::fs::write(&path,"Beta\r\n한글\r\n").unwrap();
                        s.show_tool(Pane::Source,cx);
                        s.source.update(cx,|source,cx|source.fixture_feedback(cx));
                    }).unwrap();
                    for _ in 0..60{
                        cx.background_executor().timer(std::time::Duration::from_millis(50)).await;
                        if handle.update(cx,|s,_,_|s.pane==Pane::Providers).unwrap(){break}
                    }
                    handle.update(cx,|s,w,cx|{
                        assert!(s.pane==Pane::Providers);
                        s.providers.update(cx,|p,cx|{
                            assert!(p.has_draft(cx) && !p.busy());
                            assert!(p.import_prompt("overwrite".into(),"",cx).is_err());
                        });
                        std::fs::remove_dir_all(&s.root).unwrap();
                        println!("PASS reviewed Git comments reach unsent AI draft without overwriting");
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                if std::env::var_os("KITWEFT_TEST_JUMP_ONLY").is_some(){
                    handle.update(cx,|s,w,cx|{
                        let second=s.root.join("second.txt");
                        std::fs::write(&second,"second").unwrap();
                        s.open_file(path.clone(),w,cx);
                        s.input.update(cx,|input,cx|input.replace_text_in_range(Some(0..5),"draft",w,cx));
                        s.open_file(second.clone(),w,cx);
                        s.fixture_jump("#example.txt",w,cx);
                        assert_eq!(s.document.as_ref().unwrap().path(),path);
                        assert!(s.input.read(cx).value().starts_with("draft"));
                        s.fixture_jump("#second.txt",w,cx);
                        assert_eq!(s.document.as_ref().unwrap().path(),second);
                        s.mission.update(cx,|p,cx|p.fixture_plan(cx));
                        s.fixture_jump("#Reviewer",w,cx);
                        assert!(s.pane==Pane::Control && s.agent.is_none());
                        s.show_tool(Pane::Files,cx);
                        let tab=shell::Shell::launch(&s.root,Some("exit 9".into()),w,cx).unwrap();
                        s.watch_session(&tab,cx);
                        s.shells.push(tab);
                    }).unwrap();
                    let until=std::time::Instant::now()+std::time::Duration::from_secs(6);
                    while handle.update(cx,|s,_,cx|s.shells[0].read(cx).running()).unwrap(){
                        assert!(std::time::Instant::now()<until);
                        cx.background_executor().timer(std::time::Duration::from_millis(40)).await;
                    }
                    handle.update(cx,|s,w,cx|{
                        s.fixture_jump("#Failed",w,cx);
                        assert_eq!(s.active_shell,Some(0));
                        assert!(s.shells.len()==1 && !s.shells[0].read(cx).running());
                        s.toggle_palette(w,cx);
                        s.commands.update(cx,|input,cx|input.set("#".into(),cx));
                    }).unwrap();
                    cx.background_executor().timer(std::time::Duration::from_millis(160)).await;
                    handle.update(cx,|s,w,_|{
                        assert_eq!(std::fs::read_to_string(&path).unwrap(),"Alpha\r\n한글\r\n");
                        println!("PASS open-work switcher preserves unsaved tabs and selects role and failed service without replay");
                        std::fs::remove_dir_all(&s.root).unwrap();
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                if std::env::var_os("KITWEFT_TEST_HUNKS_ONLY").is_some(){
                    let folder=path.parent().unwrap().with_extension("exchange");
                    std::fs::create_dir(&folder).unwrap();
                    std::fs::write(&path,"local\n").unwrap();
                    std::fs::write(folder.join("example.txt"),"start\r\nX\r\n중간\r\nY\r\nend\r\n").unwrap();
                    handle.update(cx,|s,_,cx|s.show_tool(Pane::Shared,cx)).unwrap();
                    for step in 0..=9 {
                        handle.update(cx,|s,_,cx|s.shared.update(cx,|p,cx|p.fixture_hunks(step,&folder,cx))).unwrap();
                        let until=std::time::Instant::now()+std::time::Duration::from_secs(8);
                        while handle.update(cx,|s,_,cx|s.shared.read(cx).fixture_wait()).unwrap(){
                            assert!(std::time::Instant::now()<until);
                            cx.background_executor().timer(std::time::Duration::from_millis(25)).await;
                        }
                        cx.background_executor().timer(std::time::Duration::from_millis(90)).await;
                    }
                    handle.update(cx,|s,w,_|{
                        std::fs::remove_dir_all(&folder).unwrap();
                        std::fs::remove_dir_all(&s.root).unwrap();
                        println!("PASS two Korean CRLF conflicts, incomplete choices, stale peer rejection and project isolation");
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                if std::env::var_os("KITWEFT_TEST_COLLAB_ONLY").is_some(){
                    let folder=path.parent().unwrap().with_extension("exchange");
                    std::fs::create_dir(&folder).unwrap();
                    std::fs::write(&path,"local\n").unwrap();
                    std::fs::write(folder.join("example.txt"),"shared\n").unwrap();
                    handle.update(cx,|s,_,cx|s.show_tool(Pane::Shared,cx)).unwrap();
                    for step in 0..=4 {
                        handle.update(cx,|s,_,cx|s.shared.update(cx,|p,cx|p.fixture_live(step,&folder,cx))).unwrap();
                        let until=std::time::Instant::now()+std::time::Duration::from_secs(8);
                        while handle.update(cx,|s,_,cx|s.shared.read(cx).fixture_wait()).unwrap(){
                            assert!(std::time::Instant::now()<until);
                            cx.background_executor().timer(std::time::Duration::from_millis(25)).await;
                        }
                        if step==1{
                            std::fs::write(folder.join("example.txt"),"peer edit\n").unwrap();
                            while !handle.update(cx,|s,_,cx|s.shared.read(cx).fixture_received_peer(cx)).unwrap(){
                                assert!(std::time::Instant::now()<until);
                                cx.background_executor().timer(std::time::Duration::from_millis(35)).await;
                            }
                            handle.update(cx,|s,_,cx|{
                                s.show_tool(Pane::Files,cx);
                                s.show_tool(Pane::Shared,cx);
                            }).unwrap();
                        }
                        cx.background_executor().timer(std::time::Duration::from_millis(60)).await;
                    }
                    handle.update(cx,|s,w,_|{
                        assert_eq!(std::fs::read_to_string(folder.join("example.txt")).unwrap(),"collaborative edit\n");
                        std::fs::remove_dir_all(&folder).unwrap();
                        std::fs::remove_dir_all(&s.root).unwrap();
                        println!("PASS live shared peer refresh, pause, dirty draft, reconnect and explicit project save");
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                #[cfg(unix)]
                if std::env::var_os("KITWEFT_TEST_TOOL_ACTIVITY").is_some(){
                    handle.update(cx,|s,_,cx|s.show_tool(Pane::Extensions,cx)).unwrap();
                    for step in 0..5 {
                        handle.update(cx,|s,_,cx|s.extensions.update(cx,|p,cx|p.fixture_activity(step,cx))).unwrap();
                        let until=std::time::Instant::now()+std::time::Duration::from_secs(8);
                        while handle.update(cx,|s,_,cx|s.extensions.read(cx).busy()).unwrap(){
                            assert!(std::time::Instant::now()<until);
                            cx.background_executor().timer(std::time::Duration::from_millis(25)).await;
                        }
                        cx.background_executor().timer(std::time::Duration::from_millis(80)).await;
                    }
                    handle.update(cx,|s,w,_|{
                        std::fs::remove_dir_all(&s.root).unwrap();
                        println!("PASS tool activity, blocked after review, started and redacted");
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                if std::env::var_os("KITWEFT_TEST_TOOLS_ONLY").is_some(){
                    let root=path.parent().unwrap();
                    let package=root.join("local-dependency");
                    std::fs::create_dir(&package).unwrap();
                    std::fs::write(root.join("package.json"),r#"{"name":"temp-app","version":"1.0.0","private":true,"dependencies":{"fixture-dep":"file:./local-dependency"}}"#).unwrap();
                    std::fs::write(package.join("package.json"),r#"{"name":"fixture-dep","version":"1.0.0","private":true}"#).unwrap();
                    assert!(std::process::Command::new("npm").current_dir(root).args(["install","--offline","--ignore-scripts","--no-audit","--no-fund","--package-lock-only"]).status().unwrap().success());
                    handle.update(cx,|s,_,cx|s.show_tool(Pane::Environment,cx)).unwrap();
                    for step in 0..5{
                        handle.update(cx,|s,_,cx|s.environment.update(cx,|e,cx|e.fixture_tools(step,cx))).unwrap();
                        let until=std::time::Instant::now()+std::time::Duration::from_secs(15);
                        while handle.update(cx,|s,_,cx|s.environment.read(cx).busy()).unwrap(){
                            assert!(std::time::Instant::now()<until);
                            cx.background_executor().timer(std::time::Duration::from_millis(35)).await;
                        }
                        if step==1{
                            handle.update(cx,|s,_,_|assert!(s.launch_review.is_none()&&s.shells.is_empty())).unwrap();
                        }
                        if step==2 || step==4 {
                            let count=if step==2 {1}else{2};
                            handle.update(cx,|s,w,cx|{
                                let script=s.service_command.read(cx).value().to_owned();
                                if step==2 {assert!(script.ends_with("toolchain list"),"{}",s.notice);}else{assert_eq!(script,"npm ci");}
                                assert!(s.launch_review.is_some() && s.shells.len()+1==count);
                                assert!(s.launch_review.as_ref().unwrap().confirm(&s.root,"other").is_err());
                                s.start_service(w,cx);
                            }).unwrap();
                            while handle.update(cx,|s,_,cx|s.resolving||s.shells.last().is_some_and(|tab|tab.read(cx).running())).unwrap(){
                                assert!(std::time::Instant::now()<until);
                                cx.background_executor().timer(std::time::Duration::from_millis(50)).await;
                            }
                            handle.update(cx,|s,_,cx|{
                                assert_eq!(s.shells.len(),count,"{}",s.notice);
                                let tab=s.shells.last().unwrap().read(cx);
                                assert!(!tab.failed_service(),"{}",tab.summary());
                                assert!(tab.review_pane==Some(Pane::Environment));
                            }).unwrap();
                        }
                    }
                    handle.update(cx,|s,w,_|{
                        assert!(s.root.join("node_modules/fixture-dep/package.json").is_file());
                        std::fs::remove_dir_all(&s.root).unwrap();
                        println!("PASS stale uninstall blocked, real rustup list and offline npm ci through service PTY");
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                if std::env::var_os("KITWEFT_TEST_PIN_ONLY").is_some(){
                    handle.update(cx,|s,_,cx|s.show_tool(Pane::Environment,cx)).unwrap();
                    for step in 0..3 {
                        handle.update(cx,|s,_,cx|s.environment.update(cx,|e,cx|e.fixture_version(step,cx))).unwrap();
                        let until=std::time::Instant::now()+std::time::Duration::from_secs(8);
                        while handle.update(cx,|s,_,cx|s.environment.read(cx).busy()).unwrap(){
                            assert!(std::time::Instant::now()<until);
                            cx.background_executor().timer(std::time::Duration::from_millis(30)).await;
                        }
                    }
                    handle.update(cx,|s,w,_|{
                        std::fs::remove_dir_all(&s.root).unwrap();
                        println!("PASS version pin creation, stale rejection and reviewed switch");
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                #[cfg(unix)]
                if std::env::var_os("KITWEFT_TEST_PERSISTENT_ONLY").is_some(){
                    for (resume,file,command) in [(false,"original","export KW_REJOIN=kept; echo $$ >> original"),(true,"resumed","test \"$KW_REJOIN\" = kept && echo $$ > resumed; echo 한글-$KW_REJOIN; sleep 0.3; exit")]{
                        handle.update(cx,|s,w,cx|{
                            s.show_tool(Pane::Recovery,cx);
                            s.persistent_shell(resume,w,cx);
                            s.persistent_shell(true,w,cx);
                            assert_eq!(s.shells.len(),1,"{}",s.notice);
                            assert!(!s.shells[0].read(cx).can_broadcast());
                            assert!(matches!(shell::Shell::persistent(&s.root,true,w,cx),Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists));
                        }).unwrap();
                        cx.background_executor().timer(std::time::Duration::from_millis(350)).await;
                        handle.update(cx,|s,w,cx|{
                            s.shells[0].update(cx,|tab,cx|{
                                tab.input.update(cx,|f,cx|f.set(command.into(),cx));
                                tab.send(w,cx);
                            });
                        }).unwrap();
                        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(6);
                        while handle.update(cx,|s,_,cx|!s.root.join(file).is_file() || (resume && s.shells[0].read(cx).running())).unwrap(){
                            assert!(std::time::Instant::now()<deadline,"{file}");
                            cx.background_executor().timer(std::time::Duration::from_millis(30)).await;
                        }
                        handle.update(cx,|s,_,cx|{
                            if resume{
                                let output=s.shells[0].read(cx).output.analysis_excerpt();
                                assert!(output.contains("한글-kept"),"{output}");
                            }
                            s.close_shell(cx);
                        }).unwrap();
                    }
                    handle.update(cx,|s,w,_|{
                        let before=std::fs::read_to_string(s.root.join("original")).unwrap();
                        assert_eq!(before.lines().count(),1);
                        assert_eq!(before,std::fs::read_to_string(s.root.join("resumed")).unwrap());
                        std::fs::remove_dir_all(&s.root).unwrap();
                        println!("PASS persistent terminal same shell PID, state, no command replay or broadcast");
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                if std::env::var_os("KITWEFT_TEST_MODEL_ONLY").is_some(){
                    if std::env::var_os("KITWEFT_TEST_EMPTY_OLLAMA").is_some(){
                        handle.update(cx,|s,_,cx|{
                            s.show_tool(Pane::Providers,cx);
                            s.providers.update(cx,|p,cx|p.fixture_empty_catalog(true,cx));
                        }).unwrap();
                        let until=std::time::Instant::now()+std::time::Duration::from_secs(22);
                        while handle.update(cx,|s,_,cx|s.providers.update(cx,|p,cx|p.fixture_empty_catalog(false,cx))).unwrap(){
                            assert!(std::time::Instant::now()<until);
                            cx.background_executor().timer(std::time::Duration::from_millis(40)).await;
                        }
                        handle.update(cx,|s,_,cx|{
                            s.show_tool(Pane::Control,cx);
                            s.mission.update(cx,|m,cx|m.fixture_ollama(0,cx));
                        }).unwrap();
                        let until=std::time::Instant::now()+std::time::Duration::from_secs(22);
                        while handle.update(cx,|s,_,cx|s.mission.update(cx,|m,cx|m.fixture_ollama(1,cx))).unwrap(){
                            assert!(std::time::Instant::now()<until);
                            cx.background_executor().timer(std::time::Duration::from_millis(40)).await;
                        }
                        handle.update(cx,|s,_,cx|s.mission.update(cx,|m,cx|m.fixture_ollama(2,cx))).unwrap();
                        println!("PASS live empty Ollama catalog for direct and role requests, synthetic role selection and stale draft rejection");
                    }
                    handle.update(cx,|s,_,cx|{
                        s.show_tool(Pane::Providers,cx);
                        s.providers.update(cx,|p,cx|p.fixture_model_choice(cx));
                    }).unwrap();
                    cx.background_executor().timer(std::time::Duration::from_millis(150)).await;
                    handle.update(cx,|s,w,cx|{
                        assert!(!s.providers.read(cx).busy() && s.agent.is_none());
                        std::fs::remove_dir_all(&s.root).unwrap();
                        println!("PASS model picker, draft protection, no generation");
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                #[cfg(target_os="macos")]
                if std::env::var_os("KITWEFT_TEST_OVERVIEW_PORT_ONLY").is_some(){
                    let other=std::net::TcpListener::bind(("127.0.0.1",0)).unwrap();
                    let root=path.parent().unwrap();
                    std::os::unix::fs::symlink(std::env::current_exe().unwrap(),root.join("listener")).unwrap();
                    handle.update(cx,|s,w,cx|{
                        let tab=shell::Shell::launch(&s.root,Some("exec ./listener --kitweft-loopback-fixture".into()),w,cx).unwrap();
                        s.watch_session(&tab,cx);
                        s.shells.push(tab);
                        s.show_tool(Pane::Overview,cx);
                    }).unwrap();
                    let until=std::time::Instant::now()+std::time::Duration::from_secs(12);
                    let port=loop{
                        let (output,summary)=handle.update(cx,|s,_,cx|{
                            let shell=s.shells[0].read(cx);
                            (shell.output.analysis_excerpt(),shell.summary())
                        }).unwrap();
                        if let Ok(port)=output.trim().parse::<u16>() && summary==format!("TCP  {port}"){break port;}
                        assert!(std::time::Instant::now()<until,"{output} · {summary}");
                        cx.background_executor().timer(std::time::Duration::from_millis(100)).await;
                    };
                    handle.update(cx,|s,_,cx|{
                        let id=s.shells[0].entity_id();
                        assert!(s.pane==Pane::Overview && s.active_shell.is_none());
                        s.resume_shell(id,cx);
                        assert_eq!(s.active_shell,Some(0));
                        s.shells[0].update(cx,|tab,cx|tab.stop(cx));
                    }).unwrap();
                    let until=std::time::Instant::now()+std::time::Duration::from_secs(6);
                    while handle.update(cx,|s,_,cx|s.shells[0].read(cx).running()).unwrap(){
                        assert!(std::time::Instant::now()<until);
                        cx.background_executor().timer(std::time::Duration::from_millis(50)).await;
                    }
                    assert!(std::net::TcpListener::bind(("127.0.0.1",port)).is_ok());
                    assert!(std::net::TcpListener::bind(other.local_addr().unwrap()).is_err());
                    handle.update(cx,|s,w,_|{
                        std::fs::remove_dir_all(&s.root).unwrap();
                        println!("PASS project overview loopback port, session selection and unrelated listener preservation");
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                if std::env::var_os("KITWEFT_TEST_MOVE_ONLY").is_some(){
                    let home=std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
                    assert_eq!(home.file_name().unwrap(),"kw-project-move-home");
                    handle.update(cx,|s,_,cx|s.show_tool(Pane::Projects,cx)).unwrap();
                    for step in 0..4{
                        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(8);
                        while handle.update(cx,|s,w,cx|s.projects.update(cx,|p,cx|p.fixture_move(step,&s.root,w,cx))).unwrap(){
                            assert!(std::time::Instant::now()<deadline);
                            cx.background_executor().timer(std::time::Duration::from_millis(40)).await;
                        }
                    }
                    handle.update(cx,|s,w,_|{
                        std::fs::remove_dir_all(&s.root).unwrap();
                        println!("PASS moved project suggestion, stale folder refusal, explicit metadata reconnect");
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                if std::env::var_os("KITWEFT_TEST_FOLDER_ONLY").is_some(){
                    handle.update(cx,|s,w,cx|{
                        let large=s.root.join("many");
                        let small=s.root.join("small");
                        std::fs::create_dir(&large).unwrap();
                        std::fs::create_dir(&small).unwrap();
                        for i in 0..2048{std::fs::write(large.join(i.to_string()),"").unwrap();}
                        std::fs::write(small.join("shown.txt"),"shown").unwrap();
                        s.browse(large,cx);
                        assert!(s.folder_scan.is_some());
                        s.open_file(path.clone(),w,cx);
                        assert_eq!(s.document.as_ref().unwrap().path(),path);
                        s.browse(small,cx);
                        s.notice="preserve the newer message".into();
                    }).unwrap();
                    let deadline=std::time::Instant::now()+std::time::Duration::from_secs(5);
                    while handle.update(cx,|s,_,_|s.folder_scan.is_some()).unwrap(){
                        assert!(std::time::Instant::now()<deadline);
                        cx.background_executor().timer(std::time::Duration::from_millis(30)).await;
                    }
                    cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
                    handle.update(cx,|s,w,_|{
                        assert_eq!(s.folder,s.root.join("small"));
                        assert_eq!(s.listing.paths,[s.folder.join("shown.txt")]);
                        assert_eq!(s.notice,"preserve the newer message");
                        assert!(s.git_available);
                        std::fs::remove_dir_all(&s.root).unwrap();
                        println!("PASS open during background scan and retain latest folder, file list and notice");
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                if std::env::var_os("KITWEFT_TEST_HOME_ONLY").is_some(){
                    let root=path.parent().unwrap();
                    let git=|args:&[&str]|{
                        assert!(std::process::Command::new("git").current_dir(root).args(["-c","user.name=fixture","-c","user.email=fixture@local.invalid","-c","commit.gpgsign=false"]).args(args).status().unwrap().success());
                    };
                    git(&["add","example.txt"]);
                    git(&["commit","-qm","base"]);
                    git(&["branch","tracker"]);
                    git(&["branch","--set-upstream-to=tracker"]);
                    git(&["commit","--allow-empty","-qm","local"]);
                    std::fs::write(&path,"staged").unwrap();
                    git(&["add","example.txt"]);
                    std::fs::write(&path,"draft").unwrap();
                    let ready=std::time::Instant::now()+std::time::Duration::from_secs(5);
                    while handle.update(cx,|s,_,_|s.folder_scan.is_some()).unwrap(){
                        assert!(std::time::Instant::now()<ready);
                        cx.background_executor().timer(std::time::Duration::from_millis(30)).await;
                    }
                    handle.update(cx,|s,w,cx|{
                        assert!(s.git_available && s.git_summary.is_none() && s.agent.is_none());
                        s.open_file(path.clone(),w,cx);
                        assert_eq!(s.document.as_ref().unwrap().path(),path);
                        s.show_tool(Pane::Overview,cx);
                        assert!(s.pane==Pane::Overview && s.git_summary.is_none());
                        assert!(s.remotes.read(cx).recent_pull_requests().is_none());
                        s.remotes.update(cx,|p,_|p.fixture_ci(0));
                        let tab=shell::Shell::launch(&s.root,Some("exit 9".into()),w,cx).unwrap();
                        s.watch_session(&tab,cx);
                        s.shells.push(tab);
                        s.changes.push(git::Change{path:"old.txt".into(),staged:true,unstaged:false});
                        s.lines.push("obsolete diff".into());
                        s.inspect(cx);
                        assert!(s.git_busy && s.changes.is_empty() && s.lines.is_empty());
                        s.show_tool(Pane::Source,cx);
                        assert!(s.pane==Pane::Overview);
                    }).unwrap();
                    let until=std::time::Instant::now()+std::time::Duration::from_secs(10);
                    while handle.update(cx,|s,_,cx|s.git_busy || s.shells[0].read(cx).running()).unwrap(){
                        assert!(std::time::Instant::now()<until);
                        cx.background_executor().timer(std::time::Duration::from_millis(30)).await;
                    }
                    handle.update(cx,|s,_,cx|{
                        assert!(s.pane==Pane::Overview && !s.remotes.read(cx).busy());
                        assert_eq!(s.document.as_ref().unwrap().path(),path);
                        assert_eq!(s.input.read(cx).value(),"draft");
                        assert!(s.changes.is_empty());
                        let files=&s.git_summary.as_ref().unwrap().files;
                        assert_eq!(files.len(),1);
                        assert!(files[0].staged && files[0].unstaged);
                        assert_eq!(files[0].path, std::path::Path::new("example.txt"));
                        assert!(s.remotes.read(cx).recent_pull_requests().unwrap()[0].contains("fixture change"));
                        println!("PASS overview keeps editor and mixed file states, tracking and cached PR without network");
                        let summary=s.git_summary.as_ref().unwrap().label();
                        assert!(summary.contains("tracker") && summary.contains("ahead 1"),"{summary}");
                        for label in ["Changed files","Staged","Unstaged"]{
                            assert!(summary.contains(&format!("{} 1",locale::tr(label))),"{summary}");
                        }
                        assert!(s.agent.is_none() && s.providers.read(cx).running_provider().is_none());
                        assert!(s.mission.read(cx).activity().is_none());
                        assert!(s.shells[0].read(cx).failed_service());
                        let id=s.shells[0].entity_id();
                        s.open_failed_service(id,cx);
                        assert_eq!(s.active_shell,Some(0));
                        s.workflow.update(cx,|p,_|p.fixture_home(0));
                        let owner=s.workflow.entity_id();
                        let targets=s.workflow.read(cx).home_steps();
                        assert_eq!(targets.len(),2);
                        assert!(targets[0].approval());
                        s.open_home_step(owner,&targets[0],cx);
                        assert!(s.pane==Pane::Workflow && s.active_shell.is_none());
                        s.workflow.update(cx,|p,_|p.fixture_home(1));
                        s.open_home_step(owner,&targets[1],cx);
                        s.workflow.update(cx,|p,_|p.fixture_home(2));
                        let current=s.workflow.read(cx).home_steps();
                        s.open_home_step(owner,&current[1],cx);
                        s.workflow.update(cx,|p,_|p.fixture_home(3));
                        assert!(s.shells.len()==1 && s.agent.is_none());
                    }).unwrap();
                    cx.background_executor().timer(std::time::Duration::from_millis(150)).await;
                    handle.update(cx,|s,_,cx|{
                        let remote=s.remotes.entity_id();
                        s.remotes.update(cx,|p,_|p.fixture_ci(0));
                        s.open_home_ci(remote,42,cx);
                        assert!(s.pane==Pane::Remote && !s.remotes.read(cx).busy());
                    }).unwrap();
                    cx.background_executor().timer(std::time::Duration::from_millis(150)).await;
                    handle.update(cx,|s,w,cx|{
                        let remote=s.remotes.entity_id();
                        s.remotes.update(cx,|p,_|p.fixture_ci(1));
                        s.open_home_ci(remote,42,cx);
                        s.remotes.update(cx,|p,_|p.fixture_ci(2));
                        assert!(!s.remotes.read(cx).busy());
                        println!("PASS exact failed service, paused step, stale workflow and CI selection without submission");
                        assert_eq!(std::fs::read_to_string(&path).unwrap(),"draft");
                        std::fs::remove_dir_all(&s.root).unwrap();
                        println!("PASS home Git tracking, mixed staged state and idle AI");
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                if std::env::var_os("KITWEFT_TEST_STASH_ONLY").is_some(){
                    let root=path.parent().unwrap();
                    let git=|args:&[&str]|{
                        assert!(std::process::Command::new("git").current_dir(root).args(args).status().unwrap().success());
                    };
                    git(&["config","user.name","Fixture"]);
                    git(&["config","user.email","fixture@local.invalid"]);
                    std::fs::write(&path,"base").unwrap();
                    git(&["add","example.txt"]);
                    git(&["commit","-qm","fixture"]);
                    std::fs::write(&path,"draft").unwrap();
                    handle.update(cx,|s,_,cx|s.show_tool(Pane::History,cx)).unwrap();
                    for step in 0..5 {
                        handle.update(cx,|s,_,cx|s.history.update(cx,|h,cx|h.fixture_stash(step,cx))).unwrap();
                        let until=std::time::Instant::now()+std::time::Duration::from_secs(12);
                        while handle.update(cx,|s,_,cx|s.history.read(cx).busy()).unwrap(){
                            assert!(std::time::Instant::now()<until);
                            cx.background_executor().timer(std::time::Duration::from_millis(40)).await;
                        }
                        cx.background_executor().timer(std::time::Duration::from_millis(100)).await;
                    }
                    handle.update(cx,|s,w,_|{
                        std::fs::remove_dir_all(&s.root).unwrap();
                        println!("PASS reviewed stash, separate apply confirmation and retained entry");
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                if std::env::var_os("KITWEFT_TEST_IDE_ONLY").is_some(){
                    handle.update(cx,|s,w,cx|{
                        let folder=s.root.with_extension("exchange");
                        std::fs::create_dir(&folder).unwrap();
                        assert!(std::process::Command::new(env!("CARGO_BIN_EXE_kitweft-desktop")).arg("--ide-send").arg(&s.root).arg(&folder).arg(&path).args(["2","1","2","3"]).status().unwrap().success());
                        s.show_tool(Pane::IdeBridge,cx);
                        s.ide_bridge.update(cx,|b,cx|b.fixture_receive(&folder,cx));
                        std::fs::write(&path,"Alpha\r\n변경\r\n").unwrap();
                        assert!(s.ide_bridge.read(cx).reviewed_external(cx).is_err());
                        std::fs::write(&path,"Alpha\r\n한글\r\n").unwrap();
                        s.open_ide_selection(w,cx);
                        let input=s.input.read(cx);
                        assert_eq!(&input.value()[input.single_range().unwrap()],"한글");
                        s.diagnostics=vec![("test".into(),kitweft_core::ide_bridge::Diagnostic{line:2,column:1,severity:"warning".into(),message:"fixture".into()})];
                        s.prepare_ide_selection(cx);
                        for include in [false,true]{s.ide_bridge.update(cx,|b,cx|b.fixture_send(include,cx));}
                        std::fs::remove_dir_all(folder).unwrap();
                        std::fs::remove_dir_all(&s.root).unwrap();
                        println!("PASS IDE selection, stale review and diagnostic consent");
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                if let Ok(adapter)=std::env::var("KITWEFT_TEST_LLDB_DAP") {
                    let source=path.with_file_name("main.rs");
                    let quiet=std::env::var_os("KITWEFT_TEST_DAP_QUIET").is_some();
                    let sleep=if quiet{"std::thread::sleep(std::time::Duration::from_secs(30));"}else{""};
                    let body=format!("fn main() {{\n    let x = 41;\n    println!(\"KITWEFT_DAP_{{}}\", x + 1);\n    {sleep}\n}}\n");
                    std::fs::write(&source,body).unwrap();
                    assert!(std::process::Command::new("rustc").arg("-g").arg(&source).arg("-o").arg(path.with_file_name("fixture")).current_dir(source.parent().unwrap()).status().unwrap().success());
                    handle.update(cx,|s,_,cx|{
                        s.show_tool(Pane::Debugger,cx);
                        s.debugger.update(cx,|debug,cx|debug.fixture_launch(&adapter,cx));
                    }).unwrap();
                    let mut entered=false;
                    let until=std::time::Instant::now()+std::time::Duration::from_secs(25);
                    while !handle.update(cx,|s,_,cx|s.debugger.update(cx,|debug,_|debug.fixture_reach_source(&mut entered))).unwrap(){
                        assert!(std::time::Instant::now()<until);
                        cx.background_executor().timer(std::time::Duration::from_millis(60)).await;
                    }
                    handle.update(cx,|s,w,cx|{
                        s.open_debug_location(w,cx);
                        assert_eq!(s.document.as_ref().unwrap().path(),source);
                        assert_eq!(s.input.read(cx).position(),(3,1));
                        if quiet{s.show_tool(Pane::Debugger,cx);}
                    }).unwrap();
                    if quiet{
                        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(22);
                        let mut resumes=0;
                        while !handle.update(cx,|s,_,cx|s.debugger.update(cx,|debug,_|debug.fixture_quiet(&mut resumes))).unwrap(){
                            assert!(std::time::Instant::now()<deadline);
                            cx.background_executor().timer(std::time::Duration::from_millis(100)).await;
                        }
                        println!("PASS quiet target remains running with no outstanding adapter request · {resumes} line-3 stops");
                    }
                    handle.update(cx,|s,_,cx|s.debugger.update(cx,|debug,_|debug.fixture_stop())).unwrap();
                    let until=std::time::Instant::now()+std::time::Duration::from_secs(6);
                    while !handle.update(cx,|s,_,cx|s.debugger.read(cx).fixture_finished()).unwrap(){
                        assert!(std::time::Instant::now()<until);
                        cx.background_executor().timer(std::time::Duration::from_millis(60)).await;
                    }
                    handle.update(cx,|s,w,_|{
                        std::fs::remove_dir_all(&s.root).unwrap();
                        println!("PASS native LLDB launch, breakpoint source at line 3, explicit disconnect");
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                #[cfg(target_os="macos")]
                if std::env::var_os("KITWEFT_TEST_LOGIN_ONLY").is_some() {
                    let home=std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
                    let temp=std::env::temp_dir().canonicalize().unwrap();
                    assert_eq!(home,temp.parent().unwrap().join("home"));
                    assert!(home.parent().unwrap().file_name().unwrap().to_string_lossy().starts_with("login-window."));
                    let project=path.parent().unwrap();
                    let store=kitweft_core::profiles::Store::open(project).unwrap();
                    store.save("fixture","echo must-not-run > started",None).unwrap();
                    handle.update(cx,|s,_,cx|{
                        s.show_tool(Pane::Profiles,cx);
                        s.service_profiles.update(cx,|p,cx|p.test_preview_login(cx));
                    }).unwrap();
                    let deadline=std::time::Instant::now()+std::time::Duration::from_secs(15);
                    while handle.update(cx,|s,_,cx|s.service_profiles.read(cx).status_pending()).unwrap(){
                        assert!(std::time::Instant::now()<deadline);
                        cx.background_executor().timer(std::time::Duration::from_millis(40)).await;
                    }
                    cx.background_executor().timer(std::time::Duration::from_millis(200)).await;
                    handle.update(cx,|s,w,cx|{
                        s.service_profiles.update(cx,|p,cx|p.test_cancel_login(cx));
                        assert!(!home.join("Library/LaunchAgents").exists());
                        assert!(!s.root.join("started").exists());
                        std::fs::remove_dir_all(&s.root).unwrap();
                        println!("PASS native login review and cancellation, no entry or service created");
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                #[cfg(target_os="macos")]
                if std::env::var_os("KITWEFT_TEST_CRAFT_PNG_ONLY").is_some() {
                    let home=std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
                    assert_eq!(home.file_name().unwrap(),"kw-craft-test-home");
                    assert!(!home.join(".kitweft/usage.sqlite").exists());
                    let root=path.parent().unwrap();
                    for name in ["before.png","after.png"] {
                        std::fs::copy(home.join(name),root.join(name)).unwrap();
                    }
                    handle.update(cx,|s,_,cx|s.show_tool(Pane::Extensions,cx)).unwrap();
                    for step in 0..6 {
                        handle.update(cx,|s,_,cx|s.extensions.update(cx,|p,cx|p.fixture_png_selection(step,cx))).unwrap();
                        let until=std::time::Instant::now()+std::time::Duration::from_secs(25);
                        while handle.update(cx,|s,_,cx|s.extensions.read(cx).busy()).unwrap(){
                            assert!(std::time::Instant::now()<until);
                            cx.background_executor().timer(std::time::Duration::from_millis(40)).await;
                        }
                        cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
                    }
                    for name in ["before.png","after.png"] {
                        assert_eq!(std::fs::read(home.join(name)).unwrap(),std::fs::read(root.join(name)).unwrap());
                    }
                    handle.update(cx,|s,w,_|{
                        std::fs::remove_dir_all(&s.root).unwrap();
                        println!("PASS PNG selection, cancellation, changed-file rejection, one completed comparison and unchanged originals");
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                if std::env::var_os("KITWEFT_TEST_MCP_IMPORT_ONLY").is_some() {
                    let config=path.with_file_name(".mcp.json");
                    let program=std::env::current_exe().unwrap();
                    let text=serde_json::json!({"mcpServers":{"Example":{"command":program,"args":["--stdio"]},"Private":{"command":program,"headers":{"Authorization":"fixture-private"}}}}).to_string();
                    std::fs::write(&config,&text).unwrap();
                    handle.update(cx,|s,w,cx|{
                        s.fixture_jump("MCP",w,cx);
                        assert!(s.pane==Pane::Extensions);
                        assert!(!s.extensions.read(cx).busy() && !s.extensions.read(cx).reviewing());
                    }).unwrap();
                    for step in 0..14{
                        handle.update(cx,|s,_,cx|{
                            if matches!(step,11|13) {
                                assert!(!s.can_switch(cx));
                                assert_eq!(s.notice,locale::tr("Finish or cancel the review in Extensions before leaving."));
                            }
                            s.extensions.update(cx,|panel,cx|panel.test_registration_step(step,cx));
                            if step==13 {assert!(s.can_switch(cx));}
                        }).unwrap();
                        let until=std::time::Instant::now()+std::time::Duration::from_secs(5);
                        while handle.update(cx,|s,_,cx|s.extensions.read(cx).busy()).unwrap(){
                            assert!(std::time::Instant::now()<until);
                            cx.background_executor().timer(std::time::Duration::from_millis(25)).await;
                        }
                        cx.background_executor().timer(std::time::Duration::from_millis(125)).await;
                    }
                    handle.update(cx,|s,w,_|{
                        assert_eq!(std::fs::read_to_string(&config).unwrap(),text);
                        let saved=std::fs::read_to_string(s.root.join("fixture-settings.json")).unwrap();
                        assert!(saved.contains("Example") && !saved.contains("fixture-private"));
                        std::fs::remove_dir_all(&s.root).unwrap();
                        println!("PASS manual and project MCP digest preview, stale tool rejection, legacy pin upgrade and project file preservation");
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                if std::env::var_os("KITWEFT_TEST_OVERLAP_ONLY").is_some() {
                    let root=path.parent().unwrap();
                    let git=|cwd:&std::path::Path,args:&[&str]|{
                        assert!(std::process::Command::new("git").current_dir(cwd).args(["-c","user.name=fixture","-c","user.email=t@local.invalid","-c","core.autocrlf=false","-c","commit.gpgsign=false","-c","core.hooksPath=disabled-hooks"]).args(args).status().unwrap().success());
                    };
                    git(root,&["add","example.txt"]);
                    git(root,&["commit","-qm","base"]);
                    let mut trees=vec![];
                    for branch in ["left","right"]{
                        let tree=kitweft_core::worktrees::create(root,branch).unwrap();
                        std::fs::write(tree.join("example.txt"),format!("{branch}\r\n한글\r\n")).unwrap();
                        git(&tree,&["commit","-qam",branch]);
                        trees.push(tree);
                    }
                    handle.update(cx,|s,_,cx|{
                        s.show_tool(Pane::Worktrees,cx);
                        s.worktrees.update(cx,|panel,cx|panel.refresh(cx));
                    }).unwrap();
                    for compare in [true,false]{
                        let until=std::time::Instant::now()+std::time::Duration::from_secs(12);
                        while handle.update(cx,|s,_,cx|s.worktrees.read(cx).busy()).unwrap(){
                            assert!(std::time::Instant::now()<until);
                            cx.background_executor().timer(std::time::Duration::from_millis(25)).await;
                        }
                        cx.background_executor().timer(std::time::Duration::from_millis(150)).await;
                        handle.update(cx,|s,_,cx|s.worktrees.update(cx,|panel,cx|{
                            if compare {panel.test_pair(cx);}else{panel.test_order_handoff(cx);}
                        })).unwrap();
                    }
                    cx.background_executor().timer(std::time::Duration::from_millis(180)).await;
                    handle.update(cx,|s,w,cx|{
                        assert!(s.pane==Pane::Integration);
                        s.integrate.update(cx,|panel,cx|panel.test_prepared_order(cx));
                        for tree in &trees {git(root,&["worktree","remove",tree.to_str().unwrap()]);}
                        assert_eq!(std::fs::read_to_string(&path).unwrap(),"Alpha\r\n한글\r\n");
                        std::fs::remove_dir_all(root).unwrap();
                        println!("PASS worktree line comparison, ordered draft, existing input retained, no merge");
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                if std::env::var_os("KITWEFT_TEST_ROLE_ONLY").is_some() {
                    let root=path.parent().unwrap();
                    for args in [&["add","example.txt"][..],&["-c","user.name=Fixture","-c","user.email=fixture@local.invalid","-c","commit.gpgsign=false","-c","core.hooksPath=disabled-hooks","commit","-qm","initial"][..]] {
                        assert!(std::process::Command::new("git").current_dir(root).args(args).status().unwrap().success());
                    }
                    let tree=kitweft_core::worktrees::create(root,"role/preview").unwrap();
                    handle.update(cx,|s,_,cx|{
                        s.mission.update(cx,|m,cx|m.fixture_plan(cx));
                        assert_eq!(s.mission.read(cx).activity(),Some((0,2,0)));
                        s.worktrees.update(cx,|_,cx|cx.emit(worktrees::AssignEdit(tree.clone())));
                    }).unwrap();
                    cx.background_executor().timer(std::time::Duration::from_millis(180)).await;
                    handle.update(cx,|s,_,cx|{
                        assert!(s.pane==Pane::Control);
                        s.mission.update(cx,|m,cx|m.check_edit_assignment(&tree,cx));
                        if std::env::var_os("KITWEFT_TEST_ROLE_POLICY").is_some(){
                            s.permissions.update(cx,|panel,cx|panel.fixture_delegation(&tree,cx));
                            println!("PASS delegated write confirmation, inheritance and user independence");
                        }
                    }).unwrap();
                    cx.background_executor().timer(std::time::Duration::from_millis(180)).await;
                    handle.update(cx,|s,w,cx|{
                        s.mission.update(cx,|m,cx|m.check_clear_assignment(cx));
                        assert!(s.agent.is_none());
                        kitweft_core::worktrees::remove(&s.root,&tree).unwrap();
                        std::fs::remove_dir_all(&s.root).unwrap();
                        println!("PASS native worktree assignment, explicit review and return to advisory without provider execution");
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                if std::env::var_os("KITWEFT_TEST_EVIDENCE_ONLY").is_some() {
                    let second=path.with_file_name("second.txt");
                    std::fs::write(&second,"secondary").unwrap();
                    handle.update(cx,|s,w,cx|{
                        assert!(std::process::Command::new("git").current_dir(&s.root).args(["add","example.txt","second.txt"]).status().unwrap().success());
                        s.open_file(second.clone(),w,cx);
                        s.open_file(path.clone(),w,cx);
                        s.split_document=Some(second.clone());
                        s.show_tool(Pane::Source,cx);
                        s.source.update(cx,|source,cx|source.review(cx));
                    }).unwrap();
                    for step in 0..3 {
                        let until=std::time::Instant::now()+std::time::Duration::from_secs(10);
                        while handle.update(cx,|s,_,cx|s.source.read(cx).busy).unwrap(){
                            assert!(std::time::Instant::now()<until);
                            cx.background_executor().timer(std::time::Duration::from_millis(25)).await;
                        }
                        handle.update(cx,|s,w,cx|{
                            if step==0 {
                                s.source.update(cx,|source,cx|source.test_delayed_check(cx));
                            }else if step==1 {
                                s.source.update(cx,|source,cx|source.test_command_change(cx));
                                s.source.update(cx,|source,cx|source.test_delayed_check(cx));
                                assert_eq!(s.buffers.len(),1);let input=s.buffers[0].input.clone();
                                input.update(cx,|i,cx|i.replace_text_in_range(Some(0..1),"다",w,cx));
                            }else{
                                s.source.update(cx,|source,cx|source.test_commit_refused(cx));
                                let db=kitweft_core::usage::Ledger::local().unwrap();
                                let events=db.timeline(kitweft_core::usage::project_id(&s.root),None,10).unwrap();
                                assert!(events.iter().any(|e|e.summary.contains("exit 0, unverified")),"{events:?}");
                                assert_eq!(std::fs::read_to_string(&second).unwrap(),"secondary");
                                assert!(!std::process::Command::new("git").current_dir(&s.root).args(["rev-parse","--verify","HEAD"]).output().unwrap().status.success());
                                std::fs::remove_dir_all(&s.root).unwrap();
                                println!("PASS split edit during successful staged test invalidates evidence and prevents commit");
                                w.remove_window();
                            }
                        }).unwrap();
                    }
                    return;
                }
                if std::env::var_os("KITWEFT_TEST_SYNTAX_ONLY").is_some() {
                    let source=path.with_file_name("한 글[1].rs");
                    std::fs::write(&source,"fn main() { println!(\"안녕 🦀\"); }\r\n").unwrap();
                    handle.update(cx,|s,w,cx|s.open_file(source.clone(),w,cx)).unwrap();
                    let until=std::time::Instant::now()+std::time::Duration::from_secs(15);
                    while handle.update(cx,|s,_,_|s.document.as_ref().is_none_or(|doc|doc.path()!=source)).unwrap(){
                        assert!(std::time::Instant::now()<until);
                        cx.background_executor().timer(std::time::Duration::from_millis(20)).await;
                    }
                    handle.update(cx,|s,_,cx|s.tree_sitter_highlight(cx)).unwrap();
                    while handle.update(cx,|s,_,_|s.checking).unwrap(){
                        assert!(std::time::Instant::now()<until);
                        cx.background_executor().timer(std::time::Duration::from_millis(20)).await;
                    }
                    cx.background_executor().timer(std::time::Duration::from_millis(200)).await;
                    handle.update(cx,|s,w,cx|{
                        assert!(s.input.read(cx).has_external_colors(),"{}",s.notice);
                        s.input.update(cx,|i,cx|i.replace_text_in_range(Some(0..2),"//",w,cx));
                        assert!(!s.input.read(cx).has_external_colors());
                        s.tree_sitter_highlight(cx);
                        assert!(!s.checking && s.notice.contains("Save"));
                        assert!(std::fs::read_to_string(&source).unwrap().starts_with("fn "));
                        std::fs::remove_dir_all(&s.root).unwrap();
                        println!("PASS installed Tree-sitter colors in GPUI, dirty invalidation, saved bytes preserved");
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                if std::env::var_os("KITWEFT_TEST_BACKUP_ONLY").is_some() {
                    let settings=path.parent().unwrap().join("settings");
                    std::fs::create_dir(&settings).unwrap();
                    let file=settings.join("groups.json");
                    let rows=(0..15).map(|i|(format!("local-{i}"),"test")).collect::<std::collections::BTreeMap<_,_>>();
                    std::fs::write(&file,serde_json::to_vec(&rows).unwrap()).unwrap();
                    let snapshot=kitweft_core::backups::create_shareable(&settings).unwrap();
                    std::fs::write(&file,"{}").unwrap();
                    handle.update(cx,|s,_,cx|{
                        s.show_tool(Pane::Backups,cx);
                        s.backups.update(cx,|panel,cx|panel.test_review(settings,snapshot.id,cx));
                    }).unwrap();
                    for review in [true,false] {
                        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(5);
                        while handle.update(cx,|s,_,cx|s.backups.read(cx).busy()).unwrap() {
                            assert!(std::time::Instant::now()<deadline);
                            cx.background_executor().timer(std::time::Duration::from_millis(30)).await;
                        }
                        cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
                        handle.update(cx,|s,w,cx|{
                            if review {
                                s.backups.update(cx,|panel,cx|panel.test_changed_destination(cx));
                            }else{
                                s.backups.read(cx).test_transfer_refused();
                                assert_eq!(std::fs::read(&file).unwrap(),b"{}");
                                std::fs::remove_dir_all(&s.root).unwrap();
                                println!("PASS backup comparison, WebDAV review and changed destination refusal");
                                w.remove_window();
                            }
                        }).unwrap();
                    }
                    return;
                }
                if std::env::var_os("KITWEFT_TEST_RETURN_ONLY").is_some() {
                    handle.update(cx, |s,_,cx| {
                        kitweft_core::tab_restore::remember(&s.root,std::slice::from_ref(&path),&path,None).unwrap();
                        session::remember_return(&session::return_file(&s.root).unwrap(),&s.root,&session::ReturnSnapshot {
                            tool_selection:Some(1234),codex_session:Some("test-session".into()),editor_tabs:Some(1),services:Some(2),terminals:Some(1),ai_sessions:Some(1),external_tools:Some(1)
                        }).unwrap();
                        s.show_tool(Pane::Recovery,cx);
                        assert_eq!(s.recovery.as_ref().unwrap().editor_tabs.status,session::ReturnStatus::Available);
                    }).unwrap();
                    cx.background_executor().timer(std::time::Duration::from_millis(300)).await;
                    handle.update(cx,|s,w,cx|{
                        assert_eq!(s.return_history.as_ref().unwrap()[0].counts,[Some(1),Some(2),Some(1),Some(1),Some(1)]);
                        s.dock=Some(Pane::Recovery);
                        s.reopen_tabs(w,cx);
                        assert_eq!(s.document.as_ref().unwrap().path(),path);
                        assert!(s.shells.is_empty() && s.agent.is_none());
                    }).unwrap();
                    cx.background_executor().timer(std::time::Duration::from_millis(300)).await;
                    handle.update(cx,|s,w,cx|{
                        s.input.update(cx,|input,cx|input.replace_text_in_range(Some(0..5),"draft",w,cx));
                        s.reopen_tabs(w,cx);
                        assert!(s.input.read(cx).value().starts_with("draft"));
                        assert!(s.shells.is_empty() && s.agent.is_none());
                        s.open_shell(w,cx);
                        s.open_shell(w,cx);
                        assert_eq!(s.shells.len(),2,"{}",s.notice);
                        let closed=s.shells[0].entity_id();
                        let live=s.shells[1].entity_id();
                        s.resume_shell(closed,cx);
                        assert_eq!(s.active_shell,Some(0));
                        s.close_shell(cx);
                        s.active_shell=None;
                        s.resume_shell(closed,cx);
                        assert_eq!(s.active_shell,None);
                        s.resume_shell(live,cx);
                        assert_eq!(s.active_shell,Some(0));
                        assert_eq!(s.shells.len(),1);
                        s.close_shell(cx);
                        println!("PASS stale shell ID rejected and surviving shell selected without spawning");
                        std::fs::remove_file(session::return_file(&s.root).unwrap()).unwrap();
                        std::fs::remove_file(kitweft_core::tab_restore::file(&s.root).unwrap()).unwrap();
                        std::fs::remove_dir_all(&s.root).unwrap();
                        println!("PASS return panel and dock, tabs, dirty protection, no session replay");
                        w.remove_window();
                    }).unwrap();
                    return;
                }
                handle
                    .update(cx, |s, w, cx| s.open_file(path.clone(), w, cx))
                    .unwrap();
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(250))
                    .await;
                handle
                    .update(cx, |s, w, cx| {
                        assert_eq!(s.input.read(cx).value(), "Alpha\r\n한글\r\n");
                        s.input.update(cx, |i, cx| {
                            i.replace_and_mark_text_in_range(Some(0..5), "ㅎ", None, w, cx);
                            i.check_composition(w, cx);
                            i.replace_text_in_range(None, "한국어", w, cx);
                            assert_eq!(i.value(), "한국어\r\n한글\r\n");
                            i.replace_text_in_range(None, "\n🦀 Rust", w, cx);
                            assert_eq!(i.position(), (2, 7));
                            i.undo_edit(w, cx);
                            assert_eq!(i.value(), "한국어\r\n한글\r\n");
                            i.undo_edit(w, cx);
                            assert_eq!(i.value(), "Alpha\r\n한글\r\n");
                            i.redo_edit(w, cx);
                            i.redo_edit(w, cx);
                            i.revert("Alpha\r\n한글\r\n", w, cx);
                            i.undo_edit(w, cx);
                        });
                        assert!(!s.can_leave(cx));
                        s.save(cx);
                        assert_eq!(
                            std::fs::read_to_string(&path).unwrap(),
                            "한국어\r\n🦀 Rust\r\n한글\r\n"
                        );
                        assert!(s.can_leave(cx));
                        assert!(s.changes.is_empty());
                        s.inspect(cx);
                    })
                    .unwrap();
                for (step, expected) in [false, true, false].into_iter().enumerate() {
                    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
                    while handle.update(cx, |s, _, _| s.git_busy).unwrap() {
                        assert!(std::time::Instant::now() < deadline);
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(40))
                            .await;
                    }
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(120))
                        .await;
                    handle
                        .update(cx, |s, _, cx| {
                            assert_eq!(s.changes.len(), 1, "{}", s.notice);
                            assert_eq!(s.changes[0].staged, expected);
                            if step < 2 {
                                s.git_action(Some(s.changes[0].clone()), cx);
                            }
                        })
                        .unwrap();
                }
                #[cfg(unix)]
                {
                    handle
                        .update(cx, |s, w, cx| {
                            assert!(s.shells.is_empty());
                            s.open_shell(w, cx);
                            s.open_shell(w, cx);
                            assert_eq!(s.shells.len(), 2, "{}", s.notice);
                            assert!(!s.can_switch(cx));
                            s.shells[1].update(cx, |shell, cx| {
                                shell.input.update(cx, |i, cx| {
                                    i.set("printf 'KIT%s\\n' WEFT; pwd".into(), cx)
                                });
                            });
                        })
                        .unwrap();
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(200))
                        .await;
                    handle
                        .update(cx, |_, w, cx| {
                            w.defer(cx, |w, cx| {
                                w.dispatch_keystroke(Keystroke::parse("enter").unwrap(), cx);
                            });
                        })
                        .unwrap();
                    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
                    loop {
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(60))
                            .await;
                        if handle
                            .update(cx, |s, _, cx| {
                                let shell = s.shells[1].read(cx);
                                assert!(
                                    !s.shells[0]
                                        .read(cx)
                                        .output
                                        .lines()
                                        .iter()
                                        .any(|l| l == "KITWEFT")
                                );
                                shell.output.lines().iter().any(|l| l == "KITWEFT")
                                    && shell
                                        .output
                                        .lines()
                                        .iter()
                                        .any(|l| l == &s.root.to_string_lossy())
                            })
                            .unwrap()
                        {
                            break;
                        }
                        assert!(
                            std::time::Instant::now() < deadline,
                            "missing terminal output"
                        );
                    }
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(350))
                        .await;
                    handle
                        .update(cx, |s, _, cx| {
                            s.close_shell(cx);
                            s.close_shell(cx);
                            assert!(s.can_switch(cx));
                        })
                        .unwrap();
                    println!("PASS shell tabs, Enter, PTY output, project cwd, workspace guard");
                }
                #[cfg(unix)]
                {
                    handle
                        .update(cx, |s, w, cx| {
                            assert!(s.shells.is_empty());
                            s.toggle_services(w, cx);
                            s.service_command.update(cx, |i, cx| {
                                i.set("printf SERVER_READY; sleep 30".into(), cx)
                            });
                            s.start_service(w, cx);
                            s.start_service(w, cx);
                            assert_eq!(s.shells.len(), 1);
                            assert!(s.notice.contains("already running"));
                            assert!(!s.can_switch(cx));
                        })
                        .unwrap();
                    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
                    loop {
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(50))
                            .await;
                        if handle
                            .update(cx, |s, _, cx| {
                                s.shells[0]
                                    .read(cx)
                                    .output
                                    .lines()
                                    .iter()
                                    .any(|l| l.contains("SERVER_READY"))
                            })
                            .unwrap()
                        {
                            break;
                        }
                        assert!(std::time::Instant::now() < deadline);
                    }
                    handle
                        .update(cx, |s, w, cx| s.toggle_services(w, cx))
                        .unwrap();
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(450))
                        .await;
                    handle
                        .update(cx, |s, _, cx| {
                            s.shells[0].update(cx, |service, cx| service.stop(cx));
                            assert!(!s.can_switch(cx));
                            s.active_shell = Some(0);
                            s.close_shell(cx);
                            assert_eq!(s.shells.len(), 1);
                        })
                        .unwrap();
                    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
                    while handle.update(cx, |s, _, cx| !s.can_switch(cx)).unwrap() {
                        assert!(std::time::Instant::now() < deadline);
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(50))
                            .await;
                    }
                    for _ in 0..10 {
                        handle
                            .update(cx, |s, w, cx| {
                                s.close_shell(cx);
                                s.service_command.update(cx, |input, cx| {
                                    input.set("printf FINAL_FAILURE >&2; exit 7".into(), cx)
                                });
                                s.start_service(w, cx);
                            })
                            .unwrap();
                        let deadline =
                            std::time::Instant::now() + std::time::Duration::from_secs(5);
                        while handle
                            .update(cx, |s, _, cx| s.shells[0].read(cx).running())
                            .unwrap()
                        {
                            assert!(std::time::Instant::now() < deadline);
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(30))
                                .await;
                        }
                        handle
                            .update(cx, |s, _, cx| {
                                let service = s.shells[0].read(cx);
                                assert!(service.summary().ends_with('7'), "{}", service.summary());
                                assert_eq!(service.output.lines()[0], "FINAL_FAILURE");
                            })
                            .unwrap();
                    }
                    println!(
                        "PASS service run, output, duplicate guard, stop and 10 fast failure logs"
                    );
                }
                if std::env::var_os("KITWEFT_TEST_CODEX").is_some() {
                    handle
                        .update(cx, |s, _, cx| {
                            s.active_shell = None;
                            s.show_services = false;
                            s.agent = Some(agent::Agent::open(&s.root, cx));
                            s.show_agent = true;
                            cx.notify();
                        })
                        .unwrap();
                    let until = std::time::Instant::now() + std::time::Duration::from_secs(25);
                    while handle
                        .update(cx, |s, _, cx| s.agent.as_ref().unwrap().read(cx).busy())
                        .unwrap()
                    {
                        assert!(std::time::Instant::now() < until);
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(100))
                            .await;
                    }
                    handle
                        .update(cx, |s, w, cx| {
                            cx.activate(true);
                            w.activate_window();
                            w.refresh();
                            assert!(!s.agent.as_ref().unwrap().read(cx).disconnected());
                        })
                        .unwrap();
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(900))
                        .await;
                    println!("PASS native Codex panel and local connection");
                }
                handle
                    .update(cx, |s, w, _| {
                        assert!(!s.git_busy);
                        assert_eq!(
                            std::fs::read_to_string(&path).unwrap(),
                            "한국어\r\n🦀 Rust\r\n한글\r\n"
                        );
                        std::fs::remove_dir_all(&s.root).unwrap();
                        println!(
                            "PASS native window, multiline IME, undo/redo, save, Stage and Unstage"
                        );
                        w.remove_window();
                    })
                    .unwrap();
            })
            .detach();
            cx.activate(true);
        });
    }
}

fn check_workspace_windows() {
    for (scenario, marker) in [
        (
            "KITWEFT_TEST_HOME_REQUEST_ONLY",
            "PASS home draft survives repeated review without sending",
        ),
        (
            "KITWEFT_TEST_PROJECT_WINDOW_ONLY",
            "PASS independent project window preserves unsent draft without sharing it",
        ),
        (
            "KITWEFT_TEST_NO_GIT_ONLY",
            "PASS missing Git preserves Korean editing and save",
        ),
        (
            "KITWEFT_TEST_MODEL_ONLY",
            "PASS model picker, draft protection, no generation",
        ),
        (
            "KITWEFT_TEST_MCP_IMPORT_ONLY",
            "PASS manual and project MCP digest preview, stale tool rejection, legacy pin upgrade and project file preservation",
        ),
    ] {
        check_window_scenario(scenario, "1".as_ref(), marker);
    }
}

fn check_window_scenario(scenario: &str, value: &std::ffi::OsStr, marker: &str) {
    use std::{env, fs, process::Command};
    let exe = env::current_exe().unwrap();
    let home = env::temp_dir().join(format!("kw-home-{}-{scenario}", std::process::id()));
    fs::create_dir(&home).unwrap();
    let mut child = Command::new(exe);
    for (name, _) in env::vars_os() {
        if name.to_string_lossy().starts_with("KITWEFT_TEST_") {
            child.env_remove(name);
        }
    }
    if scenario == "KITWEFT_TEST_NO_GIT_ONLY" {
        child.env("PATH", &home);
    }
    let result = child
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("TMPDIR", &home)
        .env("TMP", &home)
        .env("TEMP", &home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(scenario, value)
        .output();
    fs::remove_dir_all(home).unwrap();
    let output = result.unwrap();
    assert!(
        output.status.success()
            && String::from_utf8_lossy(&output.stdout)
                .lines()
                .any(|line| line == marker),
        "{scenario} failed ({})\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    println!("{marker}");
}

fn main() {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--install-check")) {
        let archive =
            std::path::absolute(std::env::args_os().nth(2).expect("Expected an archive")).unwrap();
        assert_eq!(std::env::args_os().count(), 3);
        check_window_scenario(
            "KITWEFT_TEST_LOCAL_INSTALL_ONLY",
            archive.as_os_str(),
            "PASS isolated desktop install, cancel, stale settings, checkpoint, replace, rollback, receipt",
        );
        return;
    }
    if matches!(
        std::env::args().nth(1).as_deref(),
        Some("--home-checks" | "--workspace-checks")
    ) {
        check_workspace_windows();
        return;
    }
    #[cfg(target_os = "macos")]
    if std::env::args_os().nth(1).as_deref()
        == Some(std::ffi::OsStr::new("--kitweft-loopback-fixture"))
    {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        println!("{}", listener.local_addr().unwrap().port());
        std::thread::sleep(std::time::Duration::from_secs(20));
        return;
    }
    desktop::check();
}
