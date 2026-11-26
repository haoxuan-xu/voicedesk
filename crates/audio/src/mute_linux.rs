//! Linux system output audio muting with PipeWire (`wpctl`), PulseAudio (`pactl`), and
//! ALSA (`libasound` mixer) fallback. The command parsers and three-tier fallback orchestration
//! are plain Rust so every fallback tier can be unit-tested on every host OS.

#[cfg(any(target_os = "linux", test))]
use dictation_types::{AppError, AppResult};

#[cfg(any(target_os = "linux", test))]
use crate::mute::{MuteControlSnapshot, OutputMuteSnapshot};

#[cfg(any(target_os = "linux", test))]
pub(crate) const BACKEND_WPCTL: &str = "wpctl";
#[cfg(any(target_os = "linux", test))]
pub(crate) const BACKEND_PACTL: &str = "pactl";
#[cfg(any(target_os = "linux", test))]
pub(crate) const BACKEND_ALSA: &str = "alsa";
#[cfg(any(target_os = "linux", test))]
pub(crate) const WPCTL_DEFAULT_SINK: &str = "@DEFAULT_AUDIO_SINK@";
#[cfg(any(target_os = "linux", test))]
pub(crate) const PACTL_DEFAULT_SINK: &str = "@DEFAULT_SINK@";

/// Parses `wpctl get-volume @DEFAULT_AUDIO_SINK@` output (e.g. `Volume: 0.45` or
/// `Volume: 0.45 [MUTED]`), returning `(volume, muted)`.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn parse_wpctl_volume_output(output: &str) -> Option<(f32, bool)> {
    let line = output
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    let rest = line.strip_prefix("Volume:")?.trim();
    let mut parts = rest.split_whitespace();
    let volume: f32 = parts.next()?.parse().ok()?;
    if !volume.is_finite() || volume < 0.0 {
        return None;
    }
    let muted = parts.any(|token| token.eq_ignore_ascii_case("[MUTED]"));
    Some((volume, muted))
}

/// Parses `LC_ALL=C pactl get-sink-mute <sink>` output (e.g. `Mute: yes` or `Mute: no`).
#[cfg(any(target_os = "linux", test))]
pub(crate) fn parse_pactl_mute_output(output: &str) -> Option<bool> {
    let line = output
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    let value = line.strip_prefix("Mute:")?.trim();
    if value.eq_ignore_ascii_case("yes") {
        Some(true)
    } else if value.eq_ignore_ascii_case("no") {
        Some(false)
    } else {
        None
    }
}

/// Low-level Linux operations mocked in unit tests to verify every fallback tier without shell
/// invocation or host sound daemons.
#[cfg(any(target_os = "linux", test))]
pub(crate) trait LinuxMuteOps {
    /// Executes `program` directly with separate `args` (never via a shell).
    fn run_command(&self, program: &str, args: &[&str]) -> AppResult<String>;
    fn alsa_read(&self, preferred: Option<&str>) -> AppResult<OutputMuteSnapshot>;
    fn alsa_apply_mute(&self, snapshot: &OutputMuteSnapshot) -> AppResult<()>;
    fn alsa_restore(&self, snapshot: &OutputMuteSnapshot) -> AppResult<()>;
}

#[cfg(any(target_os = "linux", test))]
fn wpctl_read(ops: &impl LinuxMuteOps, target: &str) -> AppResult<OutputMuteSnapshot> {
    let stdout = ops.run_command("wpctl", &["get-volume", target])?;
    let (volume, muted) = parse_wpctl_volume_output(&stdout).ok_or_else(|| {
        AppError::audio(format!(
            "unexpected wpctl get-volume output: {}",
            stdout.trim()
        ))
    })?;
    Ok(OutputMuteSnapshot {
        backend: BACKEND_WPCTL.to_owned(),
        target_id: Some(target.to_owned()),
        control: MuteControlSnapshot::Switch {
            muted: muted || volume <= 0.0,
            channels: Vec::new(),
        },
    })
}

#[cfg(any(target_os = "linux", test))]
fn wpctl_set_mute(ops: &impl LinuxMuteOps, target: &str, muted: bool) -> AppResult<()> {
    let flag = if muted { "1" } else { "0" };
    ops.run_command("wpctl", &["set-mute", target, flag])
        .map(|_| ())
}

#[cfg(any(target_os = "linux", test))]
fn pactl_default_sink(ops: &impl LinuxMuteOps) -> Option<String> {
    let stdout = ops.run_command("pactl", &["get-default-sink"]).ok()?;
    let sink = stdout.trim();
    (!sink.is_empty()).then(|| sink.to_owned())
}

#[cfg(any(target_os = "linux", test))]
fn pactl_read(ops: &impl LinuxMuteOps, target: Option<&str>) -> AppResult<OutputMuteSnapshot> {
    let resolved = target
        .filter(|value| !value.trim().is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| pactl_default_sink(ops))
        .unwrap_or_else(|| PACTL_DEFAULT_SINK.to_owned());
    let (sink_used, stdout) = match ops.run_command("pactl", &["get-sink-mute", &resolved]) {
        Ok(out) => (resolved, out),
        Err(error) if resolved != PACTL_DEFAULT_SINK => {
            log::warn!(
                target: "audio::mute",
                "pactl sink '{resolved}' is unavailable ({error}); falling back to default sink"
            );
            let out = ops.run_command("pactl", &["get-sink-mute", PACTL_DEFAULT_SINK])?;
            (PACTL_DEFAULT_SINK.to_owned(), out)
        }
        Err(error) => return Err(error),
    };
    let muted = parse_pactl_mute_output(&stdout).ok_or_else(|| {
        AppError::audio(format!(
            "unexpected pactl get-sink-mute output: {}",
            stdout.trim()
        ))
    })?;
    Ok(OutputMuteSnapshot {
        backend: BACKEND_PACTL.to_owned(),
        target_id: Some(sink_used),
        control: MuteControlSnapshot::Switch {
            muted,
            channels: Vec::new(),
        },
    })
}

#[cfg(any(target_os = "linux", test))]
fn pactl_set_mute(ops: &impl LinuxMuteOps, target: Option<&str>, muted: bool) -> AppResult<()> {
    let sink = target
        .filter(|value| !value.trim().is_empty())
        .unwrap_or(PACTL_DEFAULT_SINK);
    let flag = if muted { "1" } else { "0" };
    match ops.run_command("pactl", &["set-sink-mute", sink, flag]) {
        Ok(_) => Ok(()),
        Err(error) if sink != PACTL_DEFAULT_SINK => {
            log::warn!(
                target: "audio::mute",
                "pactl sink '{sink}' could not be updated ({error}); falling back to default sink"
            );
            ops.run_command("pactl", &["set-sink-mute", PACTL_DEFAULT_SINK, flag])
                .map(|_| ())
        }
        Err(error) => Err(error),
    }
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn capture_current_with(ops: &impl LinuxMuteOps) -> AppResult<OutputMuteSnapshot> {
    let wpctl_err = match wpctl_read(ops, WPCTL_DEFAULT_SINK) {
        Ok(snapshot) => return Ok(snapshot),
        Err(error) => error,
    };
    let pactl_err = match pactl_read(ops, None) {
        Ok(snapshot) => return Ok(snapshot),
        Err(error) => error,
    };
    match ops.alsa_read(None) {
        Ok(snapshot) => Ok(snapshot),
        Err(alsa_err) => Err(AppError::audio(format!(
            "no Linux audio output mute backend succeeded (wpctl: {wpctl_err}; pactl: {pactl_err}; alsa: {alsa_err})"
        ))),
    }
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn read_for_with(
    ops: &impl LinuxMuteOps,
    snapshot: &OutputMuteSnapshot,
) -> AppResult<OutputMuteSnapshot> {
    match snapshot.backend.as_str() {
        BACKEND_WPCTL => wpctl_read(
            ops,
            snapshot.target_id.as_deref().unwrap_or(WPCTL_DEFAULT_SINK),
        ),
        BACKEND_PACTL => pactl_read(ops, snapshot.target_id.as_deref()),
        BACKEND_ALSA => ops.alsa_read(snapshot.target_id.as_deref()),
        _ => capture_current_with(ops),
    }
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn apply_mute_with(
    ops: &impl LinuxMuteOps,
    snapshot: &OutputMuteSnapshot,
) -> AppResult<()> {
    match snapshot.backend.as_str() {
        BACKEND_WPCTL => wpctl_set_mute(
            ops,
            snapshot.target_id.as_deref().unwrap_or(WPCTL_DEFAULT_SINK),
            true,
        ),
        BACKEND_PACTL => pactl_set_mute(ops, snapshot.target_id.as_deref(), true),
        BACKEND_ALSA => ops.alsa_apply_mute(snapshot),
        other => Err(AppError::validation(format!(
            "unknown Linux mute backend '{other}'"
        ))),
    }
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn restore_with(
    ops: &impl LinuxMuteOps,
    snapshot: &OutputMuteSnapshot,
) -> AppResult<()> {
    match snapshot.backend.as_str() {
        BACKEND_WPCTL => {
            let muted = matches!(
                snapshot.control,
                MuteControlSnapshot::Switch { muted: true, .. }
            );
            wpctl_set_mute(
                ops,
                snapshot.target_id.as_deref().unwrap_or(WPCTL_DEFAULT_SINK),
                muted,
            )
        }
        BACKEND_PACTL => {
            let muted = matches!(
                snapshot.control,
                MuteControlSnapshot::Switch { muted: true, .. }
            );
            pactl_set_mute(ops, snapshot.target_id.as_deref(), muted)
        }
        BACKEND_ALSA => ops.alsa_restore(snapshot),
        other => Err(AppError::validation(format!(
            "unknown Linux mute backend '{other}'"
        ))),
    }
}

#[cfg(target_os = "linux")]
mod linux_impl {
    use std::process::Command;

    use alsa::mixer::{Mixer, Selem, SelemChannelId, SelemId};
    use dictation_types::{AppError, AppResult};

    use super::{
        BACKEND_ALSA, LinuxMuteOps, apply_mute_with, capture_current_with, read_for_with,
        restore_with,
    };
    use crate::mute::{MuteControlSnapshot, OutputMuteSnapshot, format_error_chain};

    const ALSA_MIXER_CARD: &str = "default";
    const ALSA_CANDIDATE_CONTROLS: &[&str] = &["Master", "PCM", "Speaker", "Headphone"];

    struct SystemLinuxOps;

    fn open_alsa_mixer() -> AppResult<Mixer> {
        Mixer::new(ALSA_MIXER_CARD, false).map_err(|error| {
            AppError::audio(format!(
                "ALSA failed to open '{ALSA_MIXER_CARD}' mixer: {}",
                format_error_chain(&error)
            ))
        })
    }

    fn find_alsa_selem<'a>(
        mixer: &'a Mixer,
        preferred: Option<&str>,
    ) -> AppResult<(String, Selem<'a>)> {
        if let Some(name) = preferred
            && let Some(selem) = mixer.find_selem(&SelemId::new(name, 0))
        {
            return Ok((name.to_owned(), selem));
        }
        for &name in ALSA_CANDIDATE_CONTROLS {
            if let Some(selem) = mixer.find_selem(&SelemId::new(name, 0))
                && (selem.has_playback_switch() || selem.has_playback_volume())
            {
                return Ok((name.to_owned(), selem));
            }
        }
        Err(AppError::audio(
            "ALSA mixer exposes no playback mute or volume control",
        ))
    }

    fn alsa_playback_channels(selem: &Selem<'_>) -> Vec<SelemChannelId> {
        let channels: Vec<SelemChannelId> = SelemChannelId::all()
            .iter()
            .copied()
            .filter(|&ch| selem.has_playback_channel(ch))
            .collect();
        if channels.is_empty() {
            vec![SelemChannelId::FrontLeft]
        } else {
            channels
        }
    }

    impl LinuxMuteOps for SystemLinuxOps {
        fn run_command(&self, program: &str, args: &[&str]) -> AppResult<String> {
            let output = Command::new(program)
                .args(args)
                .env("LC_ALL", "C")
                .output()
                .map_err(|error| {
                    AppError::audio(format!(
                        "failed to invoke '{program}': {}",
                        format_error_chain(&error)
                    ))
                })?;
            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
                return Err(AppError::audio(format!(
                    "'{program} {}' exited with {}: {}",
                    args.join(" "),
                    output.status,
                    if stderr.is_empty() {
                        "no error output"
                    } else {
                        &stderr
                    }
                )));
            }
            Ok(String::from_utf8_lossy(&output.stdout).into_owned())
        }

        fn alsa_read(&self, preferred: Option<&str>) -> AppResult<OutputMuteSnapshot> {
            let mixer = open_alsa_mixer()?;
            let (name, selem) = find_alsa_selem(&mixer, preferred)?;
            let channels = alsa_playback_channels(&selem);
            if selem.has_playback_switch() {
                let mut any_readable = false;
                let mut all_muted = true;
                for &ch in &channels {
                    if let Ok(state) = selem.get_playback_switch(ch) {
                        any_readable = true;
                        if state != 0 {
                            all_muted = false;
                        }
                    }
                }
                if any_readable {
                    return Ok(OutputMuteSnapshot {
                        backend: BACKEND_ALSA.to_owned(),
                        target_id: Some(name),
                        control: MuteControlSnapshot::Switch {
                            muted: all_muted,
                            channels: Vec::new(),
                        },
                    });
                }
            }
            if selem.has_playback_volume() {
                let (min_value, _) = selem.get_playback_volume_range();
                let mut recorded = Vec::new();
                for &ch in &channels {
                    if let Ok(value) = selem.get_playback_volume(ch) {
                        recorded.push((ch as i32, value));
                    }
                }
                if !recorded.is_empty() {
                    return Ok(OutputMuteSnapshot {
                        backend: BACKEND_ALSA.to_owned(),
                        target_id: Some(name),
                        control: MuteControlSnapshot::IntegerVolumes {
                            min_value,
                            channels: recorded,
                        },
                    });
                }
            }
            Err(AppError::audio(format!(
                "ALSA control '{name}' exposes no readable playback switch or volume"
            )))
        }

        fn alsa_apply_mute(&self, snapshot: &OutputMuteSnapshot) -> AppResult<()> {
            let mixer = open_alsa_mixer()?;
            let (name, selem) = find_alsa_selem(&mixer, snapshot.target_id.as_deref())?;
            match &snapshot.control {
                MuteControlSnapshot::Switch { .. } => {
                    selem.set_playback_switch_all(0).map_err(|error| {
                        AppError::audio(format!(
                            "ALSA failed to mute '{name}': {}",
                            format_error_chain(&error)
                        ))
                    })
                }
                MuteControlSnapshot::IntegerVolumes { min_value, .. } => {
                    selem.set_playback_volume_all(*min_value).map_err(|error| {
                        AppError::audio(format!(
                            "ALSA failed to set '{name}' volume to minimum: {}",
                            format_error_chain(&error)
                        ))
                    })
                }
                MuteControlSnapshot::ScalarVolumes { .. } => Err(AppError::validation(
                    "ALSA mixer does not use scalar volume snapshots",
                )),
            }
        }

        fn alsa_restore(&self, snapshot: &OutputMuteSnapshot) -> AppResult<()> {
            let mixer = open_alsa_mixer()?;
            let (name, selem) = find_alsa_selem(&mixer, snapshot.target_id.as_deref())?;
            match &snapshot.control {
                MuteControlSnapshot::Switch { muted, .. } => {
                    let switch_on = i32::from(!*muted);
                    selem.set_playback_switch_all(switch_on).map_err(|error| {
                        AppError::audio(format!(
                            "ALSA failed to restore '{name}' mute state: {}",
                            format_error_chain(&error)
                        ))
                    })
                }
                MuteControlSnapshot::IntegerVolumes { channels, .. } => {
                    for &(channel_id, value) in channels {
                        let Some(&channel) = SelemChannelId::all()
                            .iter()
                            .find(|&&ch| ch as i32 == channel_id)
                        else {
                            continue;
                        };
                        selem.set_playback_volume(channel, value).map_err(|error| {
                            AppError::audio(format!(
                                "ALSA failed to restore '{name}' channel {channel_id} volume: {}",
                                format_error_chain(&error)
                            ))
                        })?;
                    }
                    Ok(())
                }
                MuteControlSnapshot::ScalarVolumes { .. } => Err(AppError::validation(
                    "ALSA mixer does not use scalar volume snapshots",
                )),
            }
        }
    }

    pub(crate) fn capture_current() -> AppResult<OutputMuteSnapshot> {
        capture_current_with(&SystemLinuxOps)
    }

    pub(crate) fn read_for(snapshot: &OutputMuteSnapshot) -> AppResult<OutputMuteSnapshot> {
        read_for_with(&SystemLinuxOps, snapshot)
    }

    pub(crate) fn apply_mute(snapshot: &OutputMuteSnapshot) -> AppResult<()> {
        apply_mute_with(&SystemLinuxOps, snapshot)
    }

    pub(crate) fn restore(snapshot: &OutputMuteSnapshot) -> AppResult<()> {
        restore_with(&SystemLinuxOps, snapshot)
    }
}

#[cfg(target_os = "linux")]
pub(crate) use linux_impl::{apply_mute, capture_current, read_for, restore};

#[cfg(test)]
#[path = "mute_linux_tests.rs"]
mod tests;
