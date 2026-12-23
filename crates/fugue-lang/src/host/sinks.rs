//! Delivery of committed effects to devices, and releasing those devices.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fugue_lang_core::compiler::CompiledAsset;
use fugue_lang_core::io::{OscArg, OscMessage, OscSender, SacnLevel, SacnSender};
use fugue_lang_core::ir::{Graph, Value};
use fugue_lang_core::media::{AUDIO_PLAYER_LABEL, AudioEngine, AudioSummary};
use fugue_lang_core::runtime::EffectRecord;
use fugue_lang_library::venue::ReleasePolicy;

/// sACN universes and the priority each was last written with.
pub(crate) type Universes = BTreeMap<u16, u8>;
pub(crate) type UniverseHook = Box<dyn Fn(&Universes) + Send>;

const FIXTURE_PRIORITY: u8 = 100;
/// sACN is UDP, so the last word on a universe is repeated.
const RELEASE_REPEATS: usize = 3;
/// Receivers drop packets up to 20 sequence numbers behind the last one they
/// saw, and a new process does not know where the old one stopped. This many
/// packets reach past that window.
const RECOVERY_REPEATS: usize = 24;

/// The asset file behind each `audio.player`, resolved against `base`.
pub(crate) fn audio_files(
    graph: &Graph,
    assets: &[CompiledAsset],
    base: &Path,
) -> Result<Vec<(String, String, PathBuf)>, String> {
    graph
        .operators
        .iter()
        .filter(|operator| operator.kind == "audio.player")
        .map(|player| {
            let asset_name = player
                .params
                .string("asset")
                .ok_or_else(|| format!("audio.player `{}` has no asset parameter", player.id))?;
            let asset = assets
                .iter()
                .find(|asset| asset.name == asset_name)
                .ok_or_else(|| {
                    format!(
                        "audio.player `{}` references unknown asset `{asset_name}`",
                        player.id
                    )
                })?;
            // `join` keeps an absolute asset path as it is.
            Ok((
                player.id.to_string(),
                asset_name.to_owned(),
                base.join(&asset.path),
            ))
        })
        .collect()
}

/// Decode and arm every `audio.player`. `None` when the graph has none.
pub(crate) fn open_audio(
    graph: &Graph,
    assets: &[CompiledAsset],
    base: &Path,
    store: &Path,
) -> Result<Option<AudioEngine>, String> {
    let files = audio_files(graph, assets, base)?;
    if files.is_empty() {
        return Ok(None);
    }
    let mut engine = AudioEngine::open(store)
        .map_err(|error| format!("cannot open audio asset store: {error}"))?;
    for (player, asset, path) in files {
        engine
            .prepare_player(&player, &asset, &path, 0.0, false)
            .map_err(|error| {
                format!(
                    "cannot prepare audio.player `{player}` from `{}`: {error}",
                    path.display()
                )
            })?;
    }
    Ok(Some(engine))
}

struct BoundDevice {
    profile_path: String,
    mode: String,
    universe: u16,
    address: u16,
}

pub(crate) struct EffectSinks {
    sacn: Option<Arc<SacnSender>>,
    osc: Option<OscSender>,
    audio: Option<AudioEngine>,
    asset_root: PathBuf,
    profiles: BTreeMap<PathBuf, fugue_lang_library::lighting::GdtfProfile>,
    deployment: Option<fugue_lang_library::venue::ResolvedDeployment>,
    /// sACN universes this show has written, with the last priority used.
    universes: Universes,
    /// Called before the first write to each universe.
    on_universe: Option<UniverseHook>,
    /// Report network errors instead of failing the show.
    keep_going: bool,
    network_error: Option<String>,
}

impl EffectSinks {
    pub(crate) fn new(
        sacn: Option<Arc<SacnSender>>,
        osc: Option<&str>,
        audio: Option<AudioEngine>,
        asset_root: PathBuf,
        deployment: Option<fugue_lang_library::venue::ResolvedDeployment>,
    ) -> Result<Self, String> {
        let osc = osc
            .map(|target| {
                OscSender::new(target)
                    .map_err(|error| format!("cannot open OSC sink `{target}`: {error}"))
            })
            .transpose()?;
        Ok(Self {
            sacn,
            osc,
            audio,
            asset_root,
            profiles: BTreeMap::new(),
            deployment,
            universes: BTreeMap::new(),
            on_universe: None,
            keep_going: false,
            network_error: None,
        })
    }

    pub(crate) fn send(&mut self, effect: &EffectRecord) -> Result<(), String> {
        if effect.label == AUDIO_PLAYER_LABEL {
            if let Some(audio) = &mut self.audio {
                let gain = effect_f64(effect, "gain")? as f32;
                let play = effect_bool(effect, "play")?;
                let restart = effect
                    .payload
                    .iter()
                    .find(|(key, _)| key == "restart")
                    .and_then(|(_, value)| value.as_bool())
                    .unwrap_or(false);
                audio
                    .apply_effect(effect.operator.as_str(), gain, play, restart)
                    .map_err(|error| format!("audio player `{}`: {error}", effect.operator))?;
            } else {
                return Err(format!(
                    "audio.player effect from `{}` has no prepared audio engine",
                    effect.operator
                ));
            }
        }
        if effect.label == fugue_lang_library::lighting::FIXTURE_EFFECT_LABEL {
            let profile_path = effect_string(effect, "profile")?;
            let mode = effect_string(effect, "mode")?;
            let universe = effect_f64_int(effect, "universe", 1.0, 63_999.0)? as u16;
            let address = effect_f64_int(effect, "address", 1.0, 512.0)? as u16;
            let pan = effect_f64(effect, "pan")?;
            let tilt = effect_f64(effect, "tilt")?;
            let intensity = effect_f64(effect, "intensity")?;
            self.send_fixture(
                &profile_path,
                &mode,
                universe,
                address,
                pan,
                tilt,
                intensity,
                effect.operator.as_str(),
            )?;
        }
        if effect.label == fugue_lang_library::lighting::BOUND_FIXTURE_EFFECT_LABEL {
            let binding = effect_string(effect, "binding")?;
            let target = self.bound_device(&binding, "bound fixture", effect)?;
            let pan = effect_f64(effect, "pan")?;
            let tilt = effect_f64(effect, "tilt")?;
            let intensity = effect_f64(effect, "intensity")?;
            self.send_fixture(
                &target.profile_path,
                &target.mode,
                target.universe,
                target.address,
                pan,
                tilt,
                intensity,
                effect.operator.as_str(),
            )?;
        }
        if effect.label == fugue_lang_library::lighting::DIMMABLE_LIGHT_EFFECT_LABEL {
            let binding = effect_string(effect, "binding")?;
            let target = self.bound_device(&binding, "dimmable light", effect)?;
            let level = effect_f64(effect, "level")?;
            let profile = self.fixture_profile(&target.profile_path)?.clone();
            let channels = fugue_lang_library::lighting::encode::encode_dimmer(
                &profile,
                &target.mode,
                target.address,
                level,
            )
            .map_err(|error| {
                format!(
                    "dimmable light `{binding}` from `{}` cannot encode profile `{}`: {error}",
                    effect.operator, target.profile_path
                )
            })?;
            self.send_channels(target.universe, &channels)?;
        }
        if effect.label == fugue_lang_library::lighting::RGB_LIGHT_EFFECT_LABEL {
            let binding = effect_string(effect, "binding")?;
            let target = self.bound_device(&binding, "RGB light", effect)?;
            let red = effect_f64(effect, "red")?;
            let green = effect_f64(effect, "green")?;
            let blue = effect_f64(effect, "blue")?;
            let profile = self.fixture_profile(&target.profile_path)?.clone();
            let channels = fugue_lang_library::lighting::encode::encode_rgb(
                &profile,
                &target.mode,
                target.address,
                red,
                green,
                blue,
            )
            .map_err(|error| {
                format!(
                    "RGB light `{binding}` from `{}` cannot encode profile `{}`: {error}",
                    effect.operator, target.profile_path
                )
            })?;
            self.send_channels(target.universe, &channels)?;
        }
        if self.sacn.is_some() && effect.label == "sacn" {
            let universe = u16::try_from(effect_i64(effect, "universe")?)
                .map_err(|_| "sACN effect universe is out of range".to_owned())?;
            let channel = u16::try_from(effect_i64(effect, "channel")?)
                .map_err(|_| "sACN effect channel is out of range".to_owned())?;
            let level = u8::try_from(effect_i64(effect, "level")?)
                .map_err(|_| "sACN effect level is out of range".to_owned())?;
            let priority = u8::try_from(effect_i64(effect, "priority")?)
                .map_err(|_| "sACN effect priority is out of range".to_owned())?;
            self.claim(universe, priority);
            let sacn = self.sacn.as_ref().expect("checked above");
            let result = sacn
                .send_level(&SacnLevel::new(universe, channel, level, priority))
                .map(|_| ())
                .map_err(|error| format!("sACN send failed: {error}"));
            self.sent(result)?;
        }
        if let Some(osc) = &self.osc {
            let message = osc_message(effect);
            let result = osc
                .send_message(&message)
                .map(|_| ())
                .map_err(|error| format!("OSC send failed: {error}"));
            self.sent(result)?;
        }
        Ok(())
    }

    fn bound_device(
        &self,
        binding: &str,
        label: &str,
        effect: &EffectRecord,
    ) -> Result<BoundDevice, String> {
        let Some(deployment) = &self.deployment else {
            return Err(format!(
                "{label} `{binding}` from `{}` requires `--venue`",
                effect.operator
            ));
        };
        let Some(target) = deployment.bindings.get(binding) else {
            return Err(format!("{label} `{binding}` has no resolved venue binding"));
        };
        let Some(profile) = &target.device.profile else {
            return Err(format!(
                "{label} `{binding}` resolves to venue device `{}` without a GDTF profile",
                target.device.id
            ));
        };
        Ok(BoundDevice {
            profile_path: profile.locator.clone(),
            mode: target.device.mode.clone(),
            universe: target.device.universe,
            address: target.device.address,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn send_fixture(
        &mut self,
        profile_path: &str,
        mode: &str,
        universe: u16,
        address: u16,
        pan: f64,
        tilt: f64,
        intensity: f64,
        operator: &str,
    ) -> Result<(), String> {
        let profile = self.fixture_profile(profile_path)?.clone();
        let channels = fugue_lang_library::lighting::encode::encode_fixture(
            &profile, mode, address, pan, tilt, intensity,
        )
        .map_err(|error| {
            format!(
                "fixture effect from `{operator}` cannot encode profile `{profile_path}`: {error}"
            )
        })?;
        self.send_channels(universe, &channels)
    }

    fn send_channels(
        &mut self,
        universe: u16,
        channels: &[fugue_lang_library::lighting::encode::ChannelValue],
    ) -> Result<(), String> {
        self.claim(universe, FIXTURE_PRIORITY);
        if let Some(sacn) = &self.sacn {
            let wire = channels
                .iter()
                .map(|channel| (channel.channel, channel.value))
                .collect::<Vec<_>>();
            let result = sacn
                .send_channels(universe, &wire, FIXTURE_PRIORITY)
                .map(|_| ())
                .map_err(|error| format!("sACN fixture send failed: {error}"));
            self.sent(result)?;
        }
        Ok(())
    }

    /// Note that this show is about to drive a universe.
    fn claim(&mut self, universe: u16, priority: u8) {
        if self.sacn.is_some()
            && self.universes.insert(universe, priority) != Some(priority)
            && let Some(hook) = &self.on_universe
        {
            hook(&self.universes);
        }
    }

    /// Keep the show running when a receiver cannot be reached.
    pub(crate) fn keep_going(&mut self) {
        self.keep_going = true;
    }

    fn sent(&mut self, result: Result<(), String>) -> Result<(), String> {
        let Err(error) = result else {
            self.network_error = None;
            return Ok(());
        };
        if !self.keep_going {
            return Err(error);
        }
        if self.network_error.as_ref() != Some(&error) {
            eprintln!("fugue node: {error}");
            self.network_error = Some(error);
        }
        Ok(())
    }

    pub(crate) fn on_universe(&mut self, hook: UniverseHook) {
        self.on_universe = Some(hook);
    }

    fn fixture_profile(
        &mut self,
        path: &str,
    ) -> Result<&fugue_lang_library::lighting::GdtfProfile, String> {
        let path = Path::new(path);
        let resolved = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.asset_root.join(path)
        };
        if !self.profiles.contains_key(&resolved) {
            let profile = fugue_lang_library::gdtf::load_path(&resolved).map_err(|error| {
                format!(
                    "cannot load fixture profile `{}`: {error}",
                    resolved.display()
                )
            })?;
            self.profiles.insert(resolved.clone(), profile);
        }
        Ok(self.profiles.get(&resolved).expect("profile was inserted"))
    }

    /// Give up the devices. `Stop` sends every universe this show wrote to
    /// zero; `Hold` leaves the last levels in place. Audio always stops, since
    /// a stopped show cannot hold a sound.
    pub(crate) fn release(&mut self, policy: ReleasePolicy) -> Result<(), String> {
        let mut result = Ok(());
        if policy == ReleasePolicy::Stop
            && let Some(sacn) = &self.sacn
        {
            result = blackout(sacn, &self.universes, RELEASE_REPEATS);
        }
        self.universes.clear();
        self.stop_audio().and(result)
    }

    pub(crate) fn stop_audio(&mut self) -> Result<Option<AudioSummary>, String> {
        self.audio
            .as_mut()
            .map(|audio| {
                audio
                    .stop()
                    .map_err(|error| format!("cannot stop audio engine: {error}"))
            })
            .transpose()
    }
}

/// Send every channel of these universes to zero.
fn blackout(sacn: &SacnSender, universes: &Universes, repeats: usize) -> Result<(), String> {
    let mut result = Ok(());
    for (&universe, &priority) in universes {
        for _ in 0..repeats {
            if let Err(error) = sacn.send_channels(universe, &[], priority) {
                result = Err(format!("sACN release failed: {error}"));
            }
        }
    }
    result
}

/// Black out universes that a previous process was driving when it died.
pub(crate) fn blackout_after_crash(sacn: &SacnSender, universes: &Universes) -> Result<(), String> {
    blackout(sacn, universes, RECOVERY_REPEATS)
}

pub(crate) fn open_sacn(target: &str) -> Result<Arc<SacnSender>, String> {
    SacnSender::new(target, [0x46; 16], "fugue-cli")
        .map(Arc::new)
        .map_err(|error| format!("cannot open sACN sink `{target}`: {error}"))
}

fn effect_i64(effect: &EffectRecord, name: &str) -> Result<i64, String> {
    effect
        .payload
        .iter()
        .find(|(key, _)| key == name)
        .and_then(|(_, value)| value.as_i64())
        .ok_or_else(|| format!("effect `{}` lacks integer field `{name}`", effect.label))
}

fn effect_f64(effect: &EffectRecord, name: &str) -> Result<f64, String> {
    effect
        .payload
        .iter()
        .find(|(key, _)| key == name)
        .and_then(|(_, value)| value.as_f64())
        .ok_or_else(|| format!("effect `{}` lacks numeric field `{name}`", effect.label))
}

fn effect_string(effect: &EffectRecord, name: &str) -> Result<String, String> {
    effect
        .payload
        .iter()
        .find(|(key, _)| key == name)
        .and_then(|(_, value)| value.as_str().map(str::to_owned))
        .ok_or_else(|| format!("effect `{}` lacks string field `{name}`", effect.label))
}

fn effect_f64_int(
    effect: &EffectRecord,
    name: &str,
    minimum: f64,
    maximum: f64,
) -> Result<u64, String> {
    let value = effect_f64(effect, name)?;
    if !value.is_finite() || value.fract() != 0.0 || value < minimum || value > maximum {
        return Err(format!(
            "effect `{}` field `{name}` must be an integer in {}..={}",
            effect.label, minimum as u64, maximum as u64
        ));
    }
    Ok(value as u64)
}

fn effect_bool(effect: &EffectRecord, name: &str) -> Result<bool, String> {
    effect
        .payload
        .iter()
        .find(|(key, _)| key == name)
        .and_then(|(_, value)| value.as_bool())
        .ok_or_else(|| format!("effect `{}` lacks boolean field `{name}`", effect.label))
}

fn osc_message(effect: &EffectRecord) -> OscMessage {
    let address = format!(
        "/fugue/{}/{}",
        osc_component(effect.operator.as_str()),
        osc_component(&effect.label)
    );
    let mut message = OscMessage::new(address);
    for (name, value) in &effect.payload {
        message.push_arg(OscArg::String(name.clone()));
        message.push_arg(value_to_osc(value));
    }
    message
}

fn osc_component(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '.') {
                character
            } else {
                '_'
            }
        })
        .collect()
}

fn value_to_osc(value: &Value) -> OscArg {
    match value {
        Value::Unit => OscArg::Nil,
        Value::Bool(value) => OscArg::Bool(*value),
        Value::I64(value) => i32::try_from(*value)
            .map(OscArg::Int)
            .unwrap_or_else(|_| OscArg::String(value.to_string())),
        Value::F64(value) => OscArg::Double(*value),
        Value::String(value) => OscArg::String(value.clone()),
        Value::Duration(value) => OscArg::Double(value.as_nanos() as f64 / 1_000_000_000.0),
    }
}
