//! Send-to-terminal keybindings and default Ctrl+Left/Ctrl+Right word movement (ADR 0036).

#[cfg(unix)]
mod unix_tests {
    use std::sync::{Arc, mpsc};
    use std::time::{Duration, Instant};

    use pytty_core::{
        Action, Config, Direction, KeyAction, KeyCode, KeyEvent, Mods, Notify, PaneId,
        SpawnOptions, WindowId, Workspace,
    };

    const TIMEOUT: Duration = Duration::from_secs(10);

    struct Harness {
        ws: Workspace,
        woken: mpsc::Receiver<()>,
    }

    impl Harness {
        fn from_toml(toml: &str, script: &str) -> Self {
            let mut config = Config::from_toml(toml).unwrap();
            config.terminal.command = vec!["/bin/sh".into(), "-c".into(), script.into()];
            let (wake, woken) = mpsc::channel();
            let (ws, problems) = Workspace::new(
                config,
                Arc::new(move |_: Notify| {
                    let _ = wake.send(());
                }),
            );
            assert!(problems.is_empty(), "{problems:?}");
            Self { ws, woken }
        }

        fn open(&mut self, profile: Option<&str>) -> (WindowId, PaneId) {
            let spawn = SpawnOptions {
                profile: profile.map(str::to_owned),
                ..SpawnOptions::default()
            };
            let window = self.ws.open_window_with(None, &spawn).unwrap();
            let pane = self.ws.focused_pane(window).unwrap();
            (window, pane)
        }

        fn screen(&self, pane: PaneId) -> String {
            self.ws.session(pane).unwrap().text(false).unwrap()
        }

        fn wait_for(&mut self, pane: PaneId, text: &str) {
            let deadline = Instant::now() + TIMEOUT;
            loop {
                self.ws.poll_events();
                let mut frame = pytty_core::Frame::default();
                self.ws
                    .session(pane)
                    .unwrap()
                    .fill_frame(&mut frame)
                    .unwrap();
                let screen = self.screen(pane);
                if screen.contains(text) {
                    return;
                }
                let left = deadline.saturating_duration_since(Instant::now());
                assert!(!left.is_zero(), "no {text:?} on {screen:?}");
                let _ = self.woken.recv_timeout(left);
            }
        }
    }

    const RAW_ECHO: &str = "stty raw -echo; printf READY; exec cat -v";

    #[test]
    fn default_ctrl_arrows_send_esc_b_and_f_on_primary_screen_and_repeat() {
        let mut h = Harness::from_toml("", RAW_ECHO);
        let (_, pane) = h.open(None);
        h.wait_for(pane, "READY");

        let left = KeyEvent::press(KeyCode::ArrowLeft, Mods::CTRL);
        let right = KeyEvent::press(KeyCode::ArrowRight, Mods::CTRL);
        assert!(h.ws.key_is_bound_in(pane, &left));
        assert!(h.ws.key_is_bound_in(pane, &right));

        assert!(h.ws.key(pane, &left).unwrap());
        let left_repeat = KeyEvent {
            action: KeyAction::Repeat,
            ..left.clone()
        };
        assert!(h.ws.key(pane, &left_repeat).unwrap());
        let left_release = KeyEvent {
            action: KeyAction::Release,
            ..left.clone()
        };
        assert!(h.ws.key(pane, &left_release).unwrap());
        assert!(h.ws.key(pane, &right).unwrap());

        h.wait_for(pane, "READY^[b^[b^[f");
    }

    #[test]
    fn primary_default_falls_through_on_alt_screen_and_kitty_flags() {
        // Alternate screen: Ctrl+Left/Right pass through as xterm ^[[1;5D / ^[[1;5C.
        let alt_script = "stty raw -echo; printf '\\033[?1049hREADY'; exec cat -v";
        let mut h = Harness::from_toml("", alt_script);
        let (_, pane) = h.open(None);
        h.wait_for(pane, "READY");

        let left = KeyEvent::press(KeyCode::ArrowLeft, Mods::CTRL);
        let right = KeyEvent::press(KeyCode::ArrowRight, Mods::CTRL);
        assert!(
            !h.ws.key_is_bound_in(pane, &left),
            "primary-only default must not claim key on alternate screen"
        );
        assert!(h.ws.key(pane, &left).unwrap());
        assert!(h.ws.key(pane, &right).unwrap());
        h.wait_for(pane, "READY^[[1;5D^[[1;5C");

        // Kitty keyboard flags on primary screen: also falls through.
        let kitty_script = "stty raw -echo; printf '\\033[>1uREADY'; exec cat -v";
        let mut h = Harness::from_toml("", kitty_script);
        let (_, pane) = h.open(None);
        h.wait_for(pane, "READY");
        assert!(!h.ws.key_is_bound_in(pane, &left));
        assert!(h.ws.key(pane, &left).unwrap());
        h.wait_for(pane, "READY^[[1;5D");
    }

    #[test]
    fn always_override_fires_in_alt_screen_and_consumes_kitty_release() {
        // Kitty flag 2 (report event types) + flag 1 (disambiguate) on alternate screen.
        let script = "stty raw -echo; printf '\\033[?1049h\\033[>3uREADY'; exec cat -v";
        let toml = r#"
[keybindings]
"ctrl+left" = "send_escape:b"
"alt+x" = "primary:send_text:nope"
"#;
        let mut h = Harness::from_toml(toml, script);
        let (_, pane) = h.open(None);
        h.wait_for(pane, "READY");

        let left = KeyEvent::press(KeyCode::ArrowLeft, Mods::CTRL);
        let left_release = KeyEvent {
            action: KeyAction::Release,
            ..left.clone()
        };
        assert!(h.ws.key_is_bound_in(pane, &left));
        assert!(h.ws.key(pane, &left).unwrap());
        // Release must be consumed rather than sent as a kitty release sequence.
        assert!(h.ws.key(pane, &left_release).unwrap());

        // Custom primary: binding must NOT fire on alternate screen; sends marker after.
        let alt_x = KeyEvent::text(KeyCode::KeyX, Mods::ALT, "x");
        assert!(!h.ws.key_is_bound_in(pane, &alt_x));
        let done = KeyEvent::text(KeyCode::KeyZ, Mods::empty(), "Z");
        assert!(h.ws.key(pane, &done).unwrap());
        h.wait_for(pane, "READY^[bZ");
    }

    #[test]
    fn global_unbind_and_per_profile_overrides_and_unbind() {
        let toml = r#"
[keybindings]
"ctrl+left" = "unbind"
"alt+backspace" = "send_hex:1b 7f"

[profiles.legacy.keybindings]
"ctrl+left" = "send_escape:b"
"alt+backspace" = "unbind"
"#;
        let mut h = Harness::from_toml(toml, RAW_ECHO);
        let (_, global_pane) = h.open(None);
        h.wait_for(global_pane, "READY");

        let left = KeyEvent::press(KeyCode::ArrowLeft, Mods::CTRL);
        let alt_bs = KeyEvent::press(KeyCode::Backspace, Mods::ALT);

        // Global pane: ctrl+left is unbound (xterm ^[[1;5D), alt+backspace sends 1b 7f (^[^?).
        assert!(!h.ws.key_is_bound_in(global_pane, &left));
        assert!(h.ws.key_is_bound_in(global_pane, &alt_bs));
        assert!(h.ws.key(global_pane, &left).unwrap());
        assert!(h.ws.key(global_pane, &alt_bs).unwrap());
        h.wait_for(global_pane, "READY^[[1;5D^[^?");

        // Legacy profile pane: ctrl+left sends ^[b, alt+backspace is unbound (passes through).
        let (_, prof_pane) = h.open(Some("legacy"));
        h.wait_for(prof_pane, "READY");
        assert!(h.ws.key_is_bound_in(prof_pane, &left));
        assert!(!h.ws.key_is_bound_in(prof_pane, &alt_bs));
        assert!(h.ws.key(prof_pane, &left).unwrap());
        h.wait_for(prof_pane, "READY^[b");
    }

    /// A pane with no profile of its own has the keybindings of `default_profile`.
    #[test]
    fn the_default_profile_gives_its_send_bindings() {
        let toml = r#"
default_profile = "work"

[profiles.work.keybindings]
"ctrl+left" = "send_text:WORK"
"ctrl+right" = "unbind"

[profiles.home]
"#;
        let left = KeyEvent::press(KeyCode::ArrowLeft, Mods::CTRL);
        let right = KeyEvent::press(KeyCode::ArrowRight, Mods::CTRL);
        let mut h = Harness::from_toml(toml, RAW_ECHO);
        let (_, pane) = h.open(None);
        h.wait_for(pane, "READY");
        assert_eq!(h.ws.pane_profile(pane), None);
        assert!(
            !h.ws.key_is_bound_in(pane, &right),
            "unbound by the profile"
        );
        assert!(h.ws.key(pane, &left).unwrap());
        h.wait_for(pane, "READYWORK");

        // Another profile does not get them.
        let (_, other) = h.open(Some("home"));
        h.wait_for(other, "READY");
        assert!(h.ws.key_is_bound_in(other, &right));
        assert!(h.ws.key(other, &left).unwrap());
        h.wait_for(other, "READY^[b");
    }

    #[test]
    fn auto_profile_when_rule_switches_active_send_bindings() {
        let toml = r#"
[profiles.prod]
when = [{ host = "prod.example" }]

[profiles.prod.keybindings]
"ctrl+left" = "unbind"
"ctrl+right" = "send_text:PROD"
"#;
        let script =
            "stty raw -echo; printf '\\033]7;file://prod.example/tmp\\007READY'; exec cat -v";
        let mut h = Harness::from_toml(toml, script);
        let (_, pane) = h.open(None);
        h.wait_for(pane, "READY");
        let deadline = Instant::now() + TIMEOUT;
        while h.ws.pane_profile(pane) != Some("prod") {
            assert!(Instant::now() < deadline, "profile did not switch to prod");
            let _ = h.woken.recv_timeout(Duration::from_millis(50));
            h.ws.poll_events();
        }
        assert_eq!(h.ws.pane_profile(pane), Some("prod"));

        let left = KeyEvent::press(KeyCode::ArrowLeft, Mods::CTRL);
        let right = KeyEvent::press(KeyCode::ArrowRight, Mods::CTRL);
        assert!(!h.ws.key_is_bound_in(pane, &left));
        assert!(h.ws.key_is_bound_in(pane, &right));
        assert!(h.ws.key(pane, &left).unwrap());
        assert!(h.ws.key(pane, &right).unwrap());
        h.wait_for(pane, "READY^[[1;5DPROD");
    }

    #[test]
    fn copy_mode_blocks_send_binding_and_broadcast_and_sequences_deliver_bytes() {
        let toml = r#"
[keybindings]
"ctrl+g s" = 'send_text:STATUS\r'
"#;
        let mut h = Harness::from_toml(toml, RAW_ECHO);
        let (_, pane1) = h.open(None);
        h.wait_for(pane1, "READY");

        // In copy mode, ctrl+left does not send ESC b to the program.
        assert!(h.ws.perform(Action::CopyMode, pane1).unwrap());
        let left = KeyEvent::press(KeyCode::ArrowLeft, Mods::CTRL);
        assert!(h.ws.key(pane1, &left).unwrap());
        assert!(h.ws.perform(Action::CopyMode, pane1).unwrap());

        // Split to create pane2 and broadcast tab input.
        let spawn = SpawnOptions::default();
        assert!(
            h.ws.perform_with(Action::Split(Direction::Right), pane1, &spawn)
                .unwrap()
        );
        let pane2 =
            h.ws.focused_pane(h.ws.windows()[0])
                .expect("focused split pane");
        h.wait_for(pane2, "READY");
        assert!(h.ws.perform(Action::BroadcastTab, pane1).unwrap());

        // Send default Ctrl+Right to pane1 -> both panes receive ^[f.
        let right = KeyEvent::press(KeyCode::ArrowRight, Mods::CTRL);
        assert!(h.ws.key(pane1, &right).unwrap());
        h.wait_for(pane1, "READY^[f");
        h.wait_for(pane2, "READY^[f");

        // Key sequence ctrl+g s -> both panes receive STATUS^M.
        let g = KeyEvent::text(KeyCode::KeyG, Mods::CTRL, "g");
        let s = KeyEvent::text(KeyCode::KeyS, Mods::empty(), "s");
        assert!(h.ws.key(pane1, &g).unwrap());
        assert!(h.ws.key(pane1, &s).unwrap());
        h.wait_for(pane1, "READY^[fSTATUS^M");
        h.wait_for(pane2, "READY^[fSTATUS^M");
    }
}
