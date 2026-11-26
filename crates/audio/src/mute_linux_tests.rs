use std::sync::Mutex;

use dictation_types::{AppError, AppResult};

use super::{
    BACKEND_ALSA, BACKEND_PACTL, BACKEND_WPCTL, LinuxMuteOps, PACTL_DEFAULT_SINK,
    WPCTL_DEFAULT_SINK, apply_mute_with, capture_current_with, parse_pactl_mute_output,
    parse_wpctl_volume_output, read_for_with, restore_with,
};
use crate::mute::{MuteControlSnapshot, OutputMuteSnapshot};

#[derive(Default)]
struct FakeLinuxOps {
    wpctl_available: bool,
    wpctl_volume: f32,
    wpctl_muted: bool,
    pactl_available: bool,
    pactl_default_sink: String,
    pactl_sink_present: bool,
    pactl_muted: bool,
    alsa_available: bool,
    alsa_control: Option<MuteControlSnapshot>,
    commands: Mutex<Vec<(String, Vec<String>)>>,
    alsa_calls: Mutex<Vec<String>>,
}

impl FakeLinuxOps {
    fn recorded_commands(&self) -> Vec<(String, Vec<String>)> {
        self.commands.lock().unwrap().clone()
    }
}

impl LinuxMuteOps for FakeLinuxOps {
    fn run_command(&self, program: &str, args: &[&str]) -> AppResult<String> {
        self.commands.lock().unwrap().push((
            program.to_owned(),
            args.iter().map(|arg| (*arg).to_owned()).collect(),
        ));
        match program {
            "wpctl" => {
                if !self.wpctl_available {
                    return Err(AppError::audio("failed to invoke 'wpctl': No such file"));
                }
                match args {
                    ["get-volume", _] => {
                        let suffix = if self.wpctl_muted { " [MUTED]" } else { "" };
                        Ok(format!("Volume: {:.2}{suffix}\n", self.wpctl_volume))
                    }
                    ["set-mute", _, _] => Ok(String::new()),
                    _ => Err(AppError::audio("unexpected wpctl args")),
                }
            }
            "pactl" => {
                if !self.pactl_available {
                    return Err(AppError::audio("failed to invoke 'pactl': No such file"));
                }
                match args {
                    ["get-default-sink"] => Ok(format!("{}\n", self.pactl_default_sink)),
                    ["get-sink-mute", sink] => {
                        if *sink != PACTL_DEFAULT_SINK && !self.pactl_sink_present {
                            return Err(AppError::audio("No such entity"));
                        }
                        Ok(if self.pactl_muted {
                            "Mute: yes\n".to_owned()
                        } else {
                            "Mute: no\n".to_owned()
                        })
                    }
                    ["set-sink-mute", sink, _] => {
                        if *sink != PACTL_DEFAULT_SINK && !self.pactl_sink_present {
                            return Err(AppError::audio("No such entity"));
                        }
                        Ok(String::new())
                    }
                    _ => Err(AppError::audio("unexpected pactl args")),
                }
            }
            _ => Err(AppError::audio(format!("unexpected program {program}"))),
        }
    }

    fn alsa_read(&self, preferred: Option<&str>) -> AppResult<OutputMuteSnapshot> {
        self.alsa_calls
            .lock()
            .unwrap()
            .push(format!("read:{preferred:?}"));
        if !self.alsa_available {
            return Err(AppError::audio("ALSA mixer unavailable"));
        }
        Ok(OutputMuteSnapshot {
            backend: BACKEND_ALSA.to_owned(),
            target_id: Some(preferred.unwrap_or("Master").to_owned()),
            control: self
                .alsa_control
                .clone()
                .unwrap_or(MuteControlSnapshot::Switch {
                    muted: false,
                    channels: Vec::new(),
                }),
        })
    }

    fn alsa_apply_mute(&self, snapshot: &OutputMuteSnapshot) -> AppResult<()> {
        self.alsa_calls
            .lock()
            .unwrap()
            .push(format!("mute:{:?}", snapshot.target_id));
        Ok(())
    }

    fn alsa_restore(&self, snapshot: &OutputMuteSnapshot) -> AppResult<()> {
        self.alsa_calls
            .lock()
            .unwrap()
            .push(format!("restore:{:?}", snapshot.target_id));
        Ok(())
    }
}

#[test]
fn linux_wpctl_and_pactl_parsers_handle_standard_outputs() {
    assert_eq!(
        parse_wpctl_volume_output("Volume: 0.65\n"),
        Some((0.65, false))
    );
    assert_eq!(
        parse_wpctl_volume_output("Volume: 0.40 [MUTED]\n"),
        Some((0.40, true))
    );
    assert_eq!(
        parse_wpctl_volume_output("Volume: 0.00"),
        Some((0.0, false))
    );
    assert_eq!(parse_wpctl_volume_output("not a volume"), None);
    assert_eq!(parse_wpctl_volume_output("Volume: -0.5"), None);

    assert_eq!(parse_pactl_mute_output("Mute: yes\n"), Some(true));
    assert_eq!(parse_pactl_mute_output("Mute: no\n"), Some(false));
    assert_eq!(parse_pactl_mute_output("Mute: maybe"), None);
    assert_eq!(parse_pactl_mute_output(""), None);
}

#[test]
fn linux_wpctl_tier_handles_capture_mute_restore_without_touching_lower_tiers() {
    let ops = FakeLinuxOps {
        wpctl_available: true,
        wpctl_volume: 0.55,
        wpctl_muted: false,
        pactl_available: true,
        alsa_available: true,
        ..FakeLinuxOps::default()
    };

    let snapshot = capture_current_with(&ops).unwrap();
    assert_eq!(snapshot.backend, BACKEND_WPCTL);
    assert_eq!(snapshot.target_id.as_deref(), Some(WPCTL_DEFAULT_SINK));
    assert!(!snapshot.is_already_silent());

    apply_mute_with(&ops, &snapshot).unwrap();
    let current = read_for_with(&ops, &snapshot).unwrap();
    assert_eq!(current.backend, BACKEND_WPCTL);
    restore_with(&ops, &snapshot).unwrap();

    let commands = ops.recorded_commands();
    assert!(commands.iter().all(|(prog, _)| prog == "wpctl"));
    assert_eq!(
        commands[1],
        (
            "wpctl".to_owned(),
            vec![
                "set-mute".to_owned(),
                WPCTL_DEFAULT_SINK.to_owned(),
                "1".to_owned(),
            ]
        )
    );
    assert_eq!(
        commands[3],
        (
            "wpctl".to_owned(),
            vec![
                "set-mute".to_owned(),
                WPCTL_DEFAULT_SINK.to_owned(),
                "0".to_owned(),
            ]
        )
    );
    assert!(ops.alsa_calls.lock().unwrap().is_empty());
}

#[test]
fn linux_falls_back_from_missing_wpctl_to_pactl_and_falls_back_when_saved_sink_vanishes() {
    let mut ops = FakeLinuxOps {
        wpctl_available: false,
        pactl_available: true,
        pactl_default_sink: "alsa_output.usb-headset".to_owned(),
        pactl_sink_present: true,
        pactl_muted: false,
        alsa_available: true,
        ..FakeLinuxOps::default()
    };

    let snapshot = capture_current_with(&ops).unwrap();
    assert_eq!(snapshot.backend, BACKEND_PACTL);
    assert_eq!(
        snapshot.target_id.as_deref(),
        Some("alsa_output.usb-headset")
    );
    apply_mute_with(&ops, &snapshot).unwrap();

    ops.pactl_sink_present = false;
    let reread = read_for_with(&ops, &snapshot).unwrap();
    assert_eq!(reread.target_id.as_deref(), Some(PACTL_DEFAULT_SINK));
    restore_with(&ops, &snapshot).unwrap();

    let commands = ops.recorded_commands();
    assert_eq!(commands[0].0, "wpctl");
    assert!(commands.iter().any(|(prog, args)| {
        prog == "pactl" && args == &["set-sink-mute", "alsa_output.usb-headset", "1"]
    }));
    assert!(commands.iter().any(|(prog, args)| {
        prog == "pactl" && args == &["set-sink-mute", PACTL_DEFAULT_SINK, "0"]
    }));
    assert!(ops.alsa_calls.lock().unwrap().is_empty());
}

#[test]
fn linux_falls_back_to_alsa_when_wpctl_and_pactl_are_absent_and_aggregates_all_tier_errors() {
    let ops = FakeLinuxOps {
        wpctl_available: false,
        pactl_available: false,
        alsa_available: true,
        alsa_control: Some(MuteControlSnapshot::IntegerVolumes {
            min_value: 0,
            channels: vec![(0, 64), (1, 64)],
        }),
        ..FakeLinuxOps::default()
    };

    let snapshot = capture_current_with(&ops).unwrap();
    assert_eq!(snapshot.backend, BACKEND_ALSA);
    assert_eq!(snapshot.target_id.as_deref(), Some("Master"));
    apply_mute_with(&ops, &snapshot).unwrap();
    let reread = read_for_with(&ops, &snapshot).unwrap();
    assert_eq!(reread.backend, BACKEND_ALSA);
    restore_with(&ops, &snapshot).unwrap();

    let alsa_calls = ops.alsa_calls.lock().unwrap().clone();
    assert_eq!(
        alsa_calls,
        vec![
            "read:None",
            "mute:Some(\"Master\")",
            "read:Some(\"Master\")",
            "restore:Some(\"Master\")"
        ]
    );

    let none_available = FakeLinuxOps::default();
    let err = capture_current_with(&none_available).expect_err("all tiers unavailable");
    assert!(err.message.contains("wpctl:"), "{err}");
    assert!(err.message.contains("pactl:"), "{err}");
    assert!(err.message.contains("alsa:"), "{err}");
}
