#[test]
fn linux_sim_compositor_renders_deterministic_pixel_snapshots_across_layouts() {
    use badger_abi::TaskStatus;
    use badger_compositor::{
        Chrome, DesktopCompositor, DesktopScene, DesktopTheme, IntentOverlay, NavFocus, Rect,
        SearchVisibility, SliceFramebuffer, StatusTelemetry, ThemeMode,
    };
    use badger_intent::{IntentLookup, Intents, OpenTaskLookup, OpenTaskRef};
    use badger_workspace::{RailMode, TaskKind, Workspace};

    let mut ws = Workspace::new();
    let _ = ws.open_task(
        TaskKind::Spreadsheet,
        "Budget 2026",
        "Monthly expenses",
        TaskStatus::Idle,
        true,
    );
    let _ = ws.open_task(
        TaskKind::BackgroundJob,
        "Build Badger OS",
        "cargo xtask build",
        TaskStatus::InProgress { done: 3, total: 5 },
        false,
    );
    let _ = ws.open_task(
        TaskKind::BackgroundJob,
        "Export Report",
        "Confirm overwrite?",
        TaskStatus::PendingInput,
        false,
    );

    let engine = Intents::new();
    let mut resolver = OpenTaskLookup::<_, 8>::new(&engine);
    for task in ws.tasks() {
        resolver.add_task(OpenTaskRef::new(
            task.id().raw(),
            task.title(),
            task.status().needs_attention(),
        ));
    }
    let proposals = resolver.resolve("build");
    let pill = StatusTelemetry::new("17:45", "TUE 08 DEC", true, 88);
    let compositor = DesktopCompositor::new();

    let (w, h) = (640u32, 360u32);
    let mut buf = vec![0u32; (w * h) as usize];
    let mut fb = SliceFramebuffer::new(&mut buf, w, h).expect("slice framebuffer");

    // 1. SingleFocus + Expanded Rail + Intent Overlay
    let single_scene = DesktopScene::new(
        &ws,
        IntentOverlay::new(proposals, "build", SearchVisibility::Open, 0),
        Chrome::basic(NavFocus::Typing, pill),
        DesktopTheme::for_mode(ThemeMode::Light),
        None,
    );
    let r1 = compositor.render(&single_scene, &mut fb);
    assert_eq!(r1.dirty(), Some(Rect::new(0, 0, w, h)));
    assert!(r1.metrics().stage().rail().is_some());
    assert!(r1.metrics().stage().split_right_card().is_none());
    let hash_single = fb.checksum();

    // Re-rendering identical scene produces bit-for-bit identical pixel snapshot
    compositor.render(&single_scene, &mut fb);
    assert_eq!(fb.checksum(), hash_single);

    // 2. 2-Slot Split renders two distinct cards and respects explicit Hidden rail mode
    ws.toggle_split().expect("enter 2-slot split");
    ws.set_rail_mode(RailMode::Hidden);
    assert_eq!(ws.rail_mode(), RailMode::Hidden);
    let split_scene = DesktopScene::new(
        &ws,
        IntentOverlay::closed(proposals),
        Chrome::basic(NavFocus::Typing, pill),
        DesktopTheme::for_mode(ThemeMode::Light),
        None,
    );
    let r2 = compositor.render(&split_scene, &mut fb);
    let right_card = r2
        .metrics()
        .stage()
        .split_right_card()
        .expect("split right card");
    assert_eq!(
        r2.metrics()
            .hit_region(right_card.x() + 4, right_card.y() + 4, false),
        badger_compositor::HitRegion::SplitRightCard
    );
    let hash_split = fb.checksum();
    assert_ne!(hash_split, hash_single);

    // 3. Fullscreen hides top bar/rail while keeping the bottom shortcuts bar visible so users
    //    always know how to operate the app and exit Fullscreen (plus toggle the virtual keyboard).
    ws.toggle_fullscreen().expect("enter fullscreen");
    let full_scene = DesktopScene::new(
        &ws,
        IntentOverlay::closed(proposals),
        Chrome::basic(NavFocus::Typing, pill),
        DesktopTheme::for_mode(ThemeMode::Dark),
        None,
    );
    let r3 = compositor.render(&full_scene, &mut fb);
    assert!(r3.metrics().stage().rail().is_none());
    assert!(r3.metrics().pill().is_none());
    let bar = r3
        .metrics()
        .overlays()
        .command_bar()
        .expect("bottom shortcuts bar must remain visible in fullscreen");
    assert_eq!(bar.width(), w);
    assert_eq!(bar.bottom(), h);
    assert_eq!(
        r3.metrics().stage().primary_card(),
        Rect::new(0, 0, w, h - bar.height())
    );
    assert_ne!(fb.checksum(), hash_split);
}

#[test]
fn linux_sim_compositor_renders_declarative_ui_trees_and_rejects_ungranted_media_surface() {
    use badger_abi::TaskStatus;
    use badger_compositor::{
        AuditedUiTree, Chrome, Color, DesktopCompositor, DesktopScene, DesktopTheme,
        FakeMediaSurface, FakeUiTreeSource, FrozenUiPage, IntentOverlay, NavFocus, RingUiLog,
        SliceFramebuffer, StatusTelemetry, SurfaceGrant, UiAuditEvent, UiFault, UiFrame, UiLimits,
        UiNode, UiTree, UiTreeSource,
    };
    use badger_intent::ProposalList;
    use badger_loader::{IntentManifest, UiSurface};
    use badger_storage::AppId;
    use badger_workspace::{TaskKind, Workspace};

    let mut ws = Workspace::new();
    let camera = ws
        .open_task(
            TaskKind::Note,
            "Camera Note",
            "Live preview",
            TaskStatus::Idle,
            true,
        )
        .expect("open camera task");

    // Loader side: `ui=` in the bundle manifest decides the compositor SurfaceGrant
    let app = AppId::new(77).unwrap();
    let declarative_manifest =
        IntentManifest::parse(app, "version=1\nintent=note.create\nlabel=Cam\n").unwrap();
    let media_manifest =
        IntentManifest::parse(app, "version=1\nintent=note.create\nlabel=Cam\nui=media\n").unwrap();
    assert_eq!(declarative_manifest.ui(), UiSurface::Declarative);
    // Typed mapping loader UiSurface -> compositor SurfaceGrant (no boolean flags)
    let surface_grant = |surface: UiSurface| match surface {
        UiSurface::Declarative => SurfaceGrant::DeclarativeOnly,
        UiSurface::Media => SurfaceGrant::Media,
    };
    let denied_grant = surface_grant(declarative_manifest.least_privilege_grant().ui_surface());
    let media_grant = surface_grant(media_manifest.least_privilege_grant().ui_surface());

    // App side: publishes a tree with a MediaSurface into a frozen page
    let tree = UiTree::empty()
        .with(0, UiNode::heading("Camera").unwrap())
        .unwrap()
        .with(
            0,
            UiNode::MediaSurface {
                surface_id: 5,
                width: 160,
                height: 90,
            },
        )
        .unwrap()
        .with(0, UiNode::action("Capture", 1).unwrap())
        .unwrap();
    let page = FrozenUiPage::freeze(FakeUiTreeSource::new(tree)).unwrap();

    let mut log = RingUiLog::<4>::new();
    let mut denied_src = badger_compositor::ValidatedUiTree::new(
        page.reader(),
        UiLimits::compositor_default(),
        denied_grant,
    );
    let rejected = AuditedUiTree::new(&mut denied_src as &mut dyn UiTreeSource, &mut log).ui_tree();
    assert_eq!(rejected, Err(UiFault::MediaSurfaceDenied { surface_id: 5 }));
    let mut media_src = badger_compositor::ValidatedUiTree::new(
        page.reader(),
        UiLimits::compositor_default(),
        media_grant,
    );
    let accepted = AuditedUiTree::new(&mut media_src as &mut dyn UiTreeSource, &mut log)
        .ui_tree()
        .expect("granted media tree");
    assert_eq!(
        log.get(1),
        Some(UiAuditEvent::Accepted { nodes: 3, media: 1 })
    );

    let compositor = DesktopCompositor::new();
    let base = DesktopScene::new(
        &ws,
        IntentOverlay::closed(ProposalList::empty()),
        Chrome::basic(
            NavFocus::Typing,
            StatusTelemetry::new("09:30", "WED 09 DEC", true, 80),
        ),
        DesktopTheme::calm_light(),
        None,
    );
    let (w, h) = (640u32, 360u32);
    let mut buf = vec![0u32; (w * h) as usize];
    let mut fb = SliceFramebuffer::new(&mut buf, w, h).expect("slice framebuffer");

    compositor.render(&base, &mut fb);
    let hash_plain = fb.checksum();

    let rejected_scene = base.with_ui(UiFrame::from_outcome(camera, &rejected));
    compositor.render(&rejected_scene, &mut fb);
    let hash_rejected = fb.checksum();
    compositor.render(&rejected_scene, &mut fb);
    assert_eq!(
        fb.checksum(),
        hash_rejected,
        "deterministic rejection snapshot"
    );
    assert_ne!(hash_rejected, hash_plain);

    let lime = Color::rgb(0, 255, 0);
    let media = FakeMediaSurface::new(lime, Color::rgb(0, 0, 0), 8);
    let media_scene = base.with_ui(UiFrame::new(camera, Ok(&accepted)).with_media(&media));
    compositor.render(&media_scene, &mut fb);
    let hash_media = fb.checksum();
    assert_ne!(hash_media, hash_rejected);
    assert!(fb.pixels().iter().any(|&px| px == lime.raw()));

    // Rejected frame never shows any media pixels
    compositor.render(&rejected_scene, &mut fb);
    assert!(!fb.pixels().iter().any(|&px| px == lime.raw()));
}

#[test]
fn linux_sim_adr002_content_addressed_projects_projections_and_intent_discovery() {
    use badger_intent::{
        ContentSearchLookup, IntentLookup, Intents, OfflineOnlyLookup, ResolvedAction,
    };
    use badger_storage::{
        AppId, AuditedContentIndex, AuditedContentVault, AuditedProjectPortal,
        AuditedProjectionSink, AutoGcContentVault, CachedContentIndex, CachedTreeVault,
        ChaCha20Poly1305, ContainerArchive, ContentCatalog, ContentIndex, ContentKind,
        ContentRecord, ContentTag, ContentTitle, ContentVault, EntryKind, Fat32SafeProjectionSink,
        GatedProjectPortal, GitTreeObject, MaxSizeBoundedSink, PortalProjectionSink,
        PortalProjectionSource, PrefixFilterMode, PrefixFilteredSink, ProjectId,
        ProjectPortalRegistry, ProjectRights, ProjectTreePortal, ProjectionSource, QuotaLimit,
        RealmContentIndex, RealmId, RealmKey, RealmStorage, RingCatalogLog, RingContentLog,
        RingProjectLog, RingProjectionLog, ScopedPath, StoreContentVault, SubtreeScopedPortal,
        VaultProjectPortal, ZipProjectionSink, ZipProjectionSource,
    };
    use badger_store::{FakeRamDisk, LogStore};

    let pid = ProjectId::new(42).unwrap();
    let realm = RealmId::new(1).unwrap();
    let editor = AppId::new(100).unwrap();
    let p_cargo = ScopedPath::parse("Cargo.toml").unwrap();
    let p_main = ScopedPath::parse("src/main.rs").unwrap();
    let p_git_head = ScopedPath::parse(".git/HEAD").unwrap();

    let mut zip_buf = [0u8; 2048];
    let (snap_root, zip_len) = {
        // 1. ContentVault decorator stack on LogStore: Store -> Cached -> AutoGc -> Audited
        let disk = FakeRamDisk::<64>::new();
        let store = LogStore::<_, 64, 16, 16, 4>::format(disk, 8).unwrap();
        let mut store_vault = StoreContentVault::new(store);
        let mut cached_vault =
            CachedTreeVault::<_, 8>::new(&mut store_vault as &mut dyn ContentVault);
        let mut gc_vault = AutoGcContentVault::new(&mut cached_vault as &mut dyn ContentVault, 16);
        let mut vault = AuditedContentVault::new(
            &mut gc_vault as &mut dyn ContentVault,
            RingContentLog::<32>::new(),
        );
        let mut portal =
            VaultProjectPortal::create_empty(&mut vault as &mut dyn ContentVault, pid).unwrap();

        let mut registry = ProjectPortalRegistry::<4>::new();
        let rw_cap = registry
            .issue(pid, realm, editor, ProjectRights::ReadWrite)
            .unwrap();

        {
            let gated = GatedProjectPortal::new(&mut portal, &registry, rw_cap, pid);
            let mut audited = AuditedProjectPortal::new(gated, RingProjectLog::<16>::new());
            audited
                .write_file(
                    &p_cargo,
                    EntryKind::Blob,
                    b"[package]\nname = \"badger-demo\"\n",
                )
                .unwrap();
            audited
                .write_file(&p_main, EntryKind::Executable, b"fn main() {}\n")
                .unwrap();
            audited
                .write_file(&p_git_head, EntryKind::Blob, b"ref: refs/heads/main\n")
                .unwrap();
            assert_eq!(audited.sink().total(), 3);
        }

        // Snapshot + Git tree object projection
        let snap = portal.snapshot().unwrap();
        let root_tree = portal.vault_mut().get_tree(snap.root_tree()).unwrap();
        let git_tree = GitTreeObject::new(root_tree);
        let mut git_wire = [0u8; 512];
        let glen = git_tree.encode(&mut git_wire).unwrap();
        assert_eq!(
            GitTreeObject::<32>::decode(&git_wire[..glen])
                .unwrap()
                .object_id()
                .unwrap(),
            git_tree.object_id().unwrap()
        );

        // Subtree-scoped portal confines a tool strictly to src/
        {
            let gated = GatedProjectPortal::new(&mut portal, &registry, rw_cap, pid);
            let mut src_only = SubtreeScopedPortal::new(gated, ScopedPath::parse("src").unwrap());
            let mut src_entries = [None; 4];
            let n = src_only.list_entries(&mut src_entries).unwrap();
            assert_eq!(n, 1);
            assert_eq!(src_entries[0].unwrap().path().as_str(), "main.rs");
        }

        // Export excluding .git/ to a real Store-mode ZIP
        let zip_sink = ZipProjectionSink::<8>::new(&mut zip_buf);
        let mut filtered = PrefixFilteredSink::new(zip_sink, ".git", PrefixFilterMode::Exclude);
        PortalProjectionSource::<_, 16, 512>::new(&mut portal)
            .drive(&mut filtered)
            .unwrap();
        (snap.root_tree(), filtered.inner().bytes_written())
    };

    // Re-import ZIP into a fresh Store-backed project with FAT32 + budget guards
    {
        let dst_disk = FakeRamDisk::<64>::new();
        let dst_store = LogStore::<_, 64, 16, 16, 4>::format(dst_disk, 8).unwrap();
        let mut dst_portal =
            VaultProjectPortal::create_empty(StoreContentVault::new(dst_store), pid).unwrap();
        let sink = PortalProjectionSink::new(&mut dst_portal, true);
        let mut guarded = AuditedProjectionSink::new(
            Fat32SafeProjectionSink::new(MaxSizeBoundedSink::new(sink, 8, 1024)),
            RingProjectionLog::<8>::new(),
        );
        assert_eq!(
            ZipProjectionSource::new(&zip_buf[..zip_len])
                .drive(&mut guarded)
                .unwrap(),
            2
        );
        assert_eq!(guarded.log().total(), 2);
    }

    // 2. Folder-free end-user discovery via encrypted RealmContentIndex + ContentSearchLookup
    let loaded_catalog: ContentCatalog = {
        let idx_disk = FakeRamDisk::<64>::new();
        let idx_store = LogStore::<_, 64, 16, 16, 4>::format(idx_disk, 8).unwrap();
        let (mut svc, owner) = RealmStorage::<_, _, 4, 8, 8, 8, 1024, 1600>::bootstrap(
            idx_store,
            ChaCha20Poly1305::new(),
            99,
        );
        svc.create_realm(&owner, realm, QuotaLimit::new(4096, 32))
            .unwrap();
        let rcap = svc
            .unlock_realm(realm, RealmKey::from_bytes([0x5A; 32]).unwrap())
            .unwrap();
        let mut bundle = ContainerArchive::<8, 1024>::new();
        bundle
            .put(ScopedPath::parse("bin/shell.elf").unwrap(), b"ELF")
            .unwrap();
        let receipt = svc
            .install_package(&rcap, editor, 1, &bundle, QuotaLimit::new(2048, 16))
            .unwrap();

        let mut idx = AuditedContentIndex::new(
            CachedContentIndex::new(RealmContentIndex::new(&mut svc, receipt.data_cap()).unwrap()),
            RingCatalogLog::<8>::new(),
        );
        idx.upsert(
            ContentRecord::new(
                snap_root,
                ContentKind::Project,
                ContentTitle::parse("Badger Demo").unwrap(),
            )
            .with_tag(ContentTag::parse("rust").unwrap())
            .unwrap()
            .with_tag(ContentTag::parse("github").unwrap())
            .unwrap(),
        )
        .unwrap();
        idx.load().unwrap()
    };

    let engine = Intents::new();
    let resolver = OfflineOnlyLookup::new(ContentSearchLookup::new(&engine, &loaded_catalog));
    let proposals = resolver.resolve("github");
    let top = proposals.top().expect("project proposal");
    assert!(matches!(
        top.action(),
        ResolvedAction::OpenContent { hash, kind: ContentKind::Project, .. } if hash == snap_root
    ));
}

#[test]
fn linux_sim_adr005_stateless_intent_dispatch_focus_preservation_and_domain_isolation() {
    use badger_intent::{
        AuditedRoute, DispatchFault, DispatchOutcome, DomainIsolatedRoute, FakeIntentRoute,
        FakeSystemAction, FixedStr, FocusDisposition, FocusPreservedRoute, FollowUpState,
        IntentKind, IntentRequest, IntentRoute, Intents, OfflineOnlyRoute, OpenTaskLookup,
        OpenTaskRef, QuickAction, QuickActionLookup, ResolvedAction, RingDispatchLog,
        StatelessIntentSurface, TargetAppKind,
    };

    let engine = Intents::new();
    let mut with_tasks = OpenTaskLookup::<_, 4>::new(&engine);
    with_tasks.add_task(OpenTaskRef::new(9, "Budget Q4", false));
    let resolver = QuickActionLookup::new(with_tasks);

    let mut fake_route = FakeIntentRoute::new();
    let mut system_action = FakeSystemAction::new();
    let mut audit_log = RingDispatchLog::<16>::new();

    // 1. One-shot quick system action preserves focus without invoking the app dispatcher.
    {
        let mut focus =
            FocusPreservedRoute::new(&mut fake_route as &mut dyn IntentRoute, &mut system_action);
        let mut offline = OfflineOnlyRoute::new(&mut focus as &mut dyn IntentRoute);
        let mut isolated = DomainIsolatedRoute::<_, 8>::new(&mut offline as &mut dyn IntentRoute);
        let audited = AuditedRoute::new(&mut isolated as &mut dyn IntentRoute, &mut audit_log);
        let mut surface = StatelessIntentSurface::new(&resolver, audited);

        let quick = surface.submit("dark mode", 0).unwrap();
        assert_eq!(quick.focus_disposition(), FocusDisposition::PreserveFocus);
        assert!(matches!(
            quick,
            DispatchOutcome::QuickActionConfirmed {
                action: QuickAction::ToggleDarkMode,
                ..
            }
        ));
    }
    assert_eq!(fake_route.dispatched_count(), 0);

    // 2. App-opening intent dispatches to its dedicated Calculator target with query payload.
    {
        let mut focus =
            FocusPreservedRoute::new(&mut fake_route as &mut dyn IntentRoute, &mut system_action);
        let mut offline = OfflineOnlyRoute::new(&mut focus as &mut dyn IntentRoute);
        let mut isolated = DomainIsolatedRoute::<_, 8>::new(&mut offline as &mut dyn IntentRoute);
        let audited = AuditedRoute::new(&mut isolated as &mut dyn IntentRoute, &mut audit_log);
        let mut surface = StatelessIntentSurface::new(&resolver, audited);

        let calc = surface.submit("42 * 13", 0).unwrap();
        assert_eq!(calc.focus_disposition(), FocusDisposition::FocusApp);
        assert_eq!(
            calc,
            DispatchOutcome::AppTaskOpened {
                task_id: 1,
                target: TargetAppKind::Calculator,
                follow_up: FollowUpState::Settled,
            }
        );
    }
    assert_eq!(fake_route.last_query(), "42 * 13");

    {
        let mut focus =
            FocusPreservedRoute::new(&mut fake_route as &mut dyn IntentRoute, &mut system_action);
        let mut offline = OfflineOnlyRoute::new(&mut focus as &mut dyn IntentRoute);
        let mut isolated = DomainIsolatedRoute::<_, 8>::new(&mut offline as &mut dyn IntentRoute);
        let audited = AuditedRoute::new(&mut isolated as &mut dyn IntentRoute, &mut audit_log);
        let mut surface = StatelessIntentSurface::new(&resolver, audited);

        // 3. Settings intent signals follow-up input via FollowUpState::PendingInput.
        let settings = surface.submit("settings", 0).unwrap();
        assert_eq!(
            settings,
            DispatchOutcome::AppTaskOpened {
                task_id: 2,
                target: TargetAppKind::Settings,
                follow_up: FollowUpState::PendingInput,
            }
        );

        // 4. Open task switching focuses the existing task directly.
        let switched = surface.submit("budget", 0).unwrap();
        assert_eq!(
            switched,
            DispatchOutcome::ExistingTaskFocused { task_id: 9 }
        );

        // 5. OfflineOnlyRoute rejects external WebSearch dispatch.
        let blocked = surface.submit("Rezept Pfannkuchen", 0).unwrap_err();
        assert_eq!(blocked, DispatchFault::OfflinePolicyBlocked);

        // 6. DomainIsolatedRoute rejects a catch-all cross-domain app.
        let app_calc = IntentRequest::new(
            ResolvedAction::LaunchApp {
                app_id: 500,
                intent: IntentKind::CalculatorOpen,
                label: FixedStr::from_str_truncating("PocketCalc"),
            },
            "7 * 8",
        );
        assert!(surface.dispatch_request(app_calc).is_ok());

        let catch_all_attempt = IntentRequest::new(
            ResolvedAction::LaunchApp {
                app_id: 500,
                intent: IntentKind::SystemSettings,
                label: FixedStr::from_str_truncating("CatchAllOutput"),
            },
            "wifi password",
        );
        assert_eq!(
            surface.dispatch_request(catch_all_attempt),
            Err(DispatchFault::CrossDomainCatchAllForbidden { app_id: 500 })
        );
    }

    // 7. Audit log captured all 7 dispatch attempts.
    assert_eq!(audit_log.total(), 7);
}

#[test]
fn linux_sim_i18n_live_language_switch_end_to_end() {
    use badger_abi::{CapSlot, FrozenPage, LanguageTag, TaskStatus};
    use badger_compositor::{
        Chrome, DesktopCompositor, DesktopScene, DesktopStrings, IntentOverlay, NavFocus,
        PixelChecksum, SearchVisibility, ShortcutPopupState, SliceFramebuffer, StatusTelemetry,
        ThemeMode,
    };
    use badger_intent::{
        AppCommandLookup, IntentKind, IntentLookup, Intents, ResolvedAction, StickyIntentLookup,
        SystemLanguagePack,
    };
    use badger_privacy::{
        SecureAttentionKey, SettingKey, SettingValue, SettingsCatalog, SettingsVault,
    };
    use badger_storage::AppId;
    use badger_text::{
        DocumentKind, EditorCommands, EditorSession, NullDiagnostics, ProseLens, TextBuffer,
    };
    use badger_virtio_input::{
        evdev, EvdevInputSource, FakeRawEventSource, InputSource, LocalizedInput, LocalizedKeymap,
        PointerBounds, RawInputEvent, RingInputLog,
    };
    use badger_workspace::{TaskKind, Workspace};

    let mut sak = SecureAttentionKey::new(0x1188);
    let mut settings: SettingsVault = SettingsVault::new(0x1188, FrozenPage::new(CapSlot::new(9)));
    let app = AppId::new(1).unwrap();

    let mut engine = StickyIntentLookup::new(Intents::new());
    let mut editor = EditorSession::open(
        TextBuffer::<128>::parse("Hello world").unwrap(),
        DocumentKind::Prose,
        ProseLens::new(),
        NullDiagnostics::new(),
    );
    let cmds = EditorCommands::new(DocumentKind::Prose);

    let mut raw = FakeRawEventSource::<12>::new();
    assert!(raw.push(RawInputEvent::key_press(evdev::KEY_Y)));
    assert!(raw.push(RawInputEvent::key_press(evdev::KEY_Y)));
    assert!(raw.push(RawInputEvent::key_press(evdev::KEY_APOSTROPHE)));
    assert!(raw.push(RawInputEvent::key_press(evdev::KEY_RIGHTALT)));
    assert!(raw.push(RawInputEvent::key_press(evdev::KEY_Q)));
    assert!(raw.push(RawInputEvent::key_release(evdev::KEY_RIGHTALT)));
    assert!(raw.push(RawInputEvent::key_press(evdev::KEY_Y)));
    let evdev = EvdevInputSource::with_keymap(
        raw,
        LocalizedKeymap::for_language(settings.snapshot().locale()),
        PointerBounds::new(640, 480),
    );
    let mut input = badger_virtio_input::ObservedInputSource::new(evdev, RingInputLog::<8>::new());

    let mut ws = Workspace::new();
    ws.open_task(TaskKind::Note, "Draft", "Body", TaskStatus::Idle, true)
        .unwrap();
    let compositor = DesktopCompositor::new();
    let render_checksum = |lang: LanguageTag, proposals, sheet| {
        let strings = DesktopStrings::for_language(lang);
        let scene = DesktopScene::new(
            &ws,
            IntentOverlay::new(proposals, "", SearchVisibility::Open, 0),
            Chrome::basic(
                NavFocus::Typing,
                StatusTelemetry::new("10:00", "SAT 19 DEC", true, 95),
            )
            .with_shortcut_popup(ShortcutPopupState::open(sheet))
            .with_strings(strings),
            badger_compositor::DesktopTheme::for_mode(ThemeMode::Light),
            None,
        );
        let mut pixels = vec![0u32; 640 * 360];
        let mut fb = SliceFramebuffer::new(&mut pixels, 640, 360).unwrap();
        compositor.render(&scene, &mut fb);
        PixelChecksum::new(&pixels).value()
    };

    // 1. Initial EN state
    assert_eq!(settings.snapshot().locale(), LanguageTag::EN_US);
    assert_eq!(
        engine.resolve("brief history").top().unwrap().action(),
        ResolvedAction::BuiltIn(IntentKind::WebSearch)
    );
    assert_eq!(editor.shortcut_sheet().title(), "TEXT · WRITE");
    assert_eq!(
        input
            .poll_event()
            .unwrap()
            .unwrap()
            .as_key()
            .unwrap()
            .text(),
        Some('y')
    );
    let en_hash = render_checksum(
        settings.snapshot().locale(),
        engine.resolve(""),
        editor.shortcut_sheet(),
    );

    // 2. Trusted-Path live switch EN -> DE (via de-DE regional tag)
    let pid_de = settings
        .propose(
            app,
            SettingKey::Locale,
            SettingValue::Locale(LanguageTag::DE_DE),
        )
        .unwrap();
    let snap_de = settings.confirm(sak.press(), pid_de).unwrap();
    let de_lang = snap_de.locale();
    engine.inner_mut().set_language(de_lang);
    engine.invalidate();
    editor.set_language(de_lang);
    input.set_language(de_lang);

    let de_pack = SystemLanguagePack::for_language(de_lang);
    assert_eq!(
        engine.resolve("neue tabelle").top().unwrap().action(),
        ResolvedAction::BuiltIn(IntentKind::SpreadsheetCreate)
    );
    let de_cmd_lookup = AppCommandLookup::for_language(&engine, 1, cmds.specs(), de_pack);
    assert_eq!(
        de_cmd_lookup
            .resolve("rückgängig")
            .top()
            .unwrap()
            .label_for(&de_pack)
            .as_str(),
        "Rückgängig"
    );
    // False-friend regression: "bald" in DE must NOT trigger Bold.
    assert_eq!(
        de_cmd_lookup.resolve("bald").top().unwrap().action(),
        ResolvedAction::BuiltIn(IntentKind::WebSearch)
    );
    assert_eq!(editor.shortcut_sheet().title(), "TEXT · SCHREIBEN");
    assert_eq!(
        input
            .poll_event()
            .unwrap()
            .unwrap()
            .as_key()
            .unwrap()
            .text(),
        Some('z')
    );
    assert_eq!(
        input
            .poll_event()
            .unwrap()
            .unwrap()
            .as_key()
            .unwrap()
            .text(),
        Some('ä')
    );
    assert_eq!(
        input
            .poll_event()
            .unwrap()
            .unwrap()
            .as_key()
            .unwrap()
            .text(),
        Some('@')
    );
    let de_hash = render_checksum(de_lang, engine.resolve(""), editor.shortcut_sheet());
    assert_ne!(
        en_hash, de_hash,
        "EN and DE rendered desktop frames must differ"
    );

    // 3. Trusted-Path live switch DE -> EN
    let pid_en = settings
        .propose(
            app,
            SettingKey::Locale,
            SettingValue::Locale(LanguageTag::EN_US),
        )
        .unwrap();
    let snap_en = settings.confirm(sak.press(), pid_en).unwrap();
    let en_lang = snap_en.locale();
    engine.inner_mut().set_language(en_lang);
    engine.invalidate();
    editor.set_language(en_lang);
    input.set_language(en_lang);

    assert_eq!(
        engine.resolve("brief history").top().unwrap().action(),
        ResolvedAction::BuiltIn(IntentKind::WebSearch)
    );
    assert_eq!(editor.shortcut_sheet().title(), "TEXT · WRITE");
    assert_eq!(
        input
            .poll_event()
            .unwrap()
            .unwrap()
            .as_key()
            .unwrap()
            .text(),
        Some('y')
    );
    let restored_en_hash = render_checksum(en_lang, engine.resolve(""), editor.shortcut_sheet());
    assert_eq!(
        en_hash, restored_en_hash,
        "EN -> DE -> EN round-trip must restore identical pixel snapshot"
    );
}
