//! What a game shows and plays beyond its world: sounds and on-screen widgets.
//! The engine only records them; the play page plays the sounds (Web Audio)
//! and lays out the widgets (HTML).
//!
//! Sounds stand in for `USoundBase` assets: each is a short synthesised tone
//! (a waveform sweeping from one pitch to another under an attack-decay
//! envelope), so a game needs no audio files. A set of built-in sounds
//! ([`BUILTIN_SOUNDS`]) is always there, and the `sound` scene command defines
//! more. Blueprint's `PlaySound2D` and `PlaySoundAtLocation` play them.
//!
//! Widgets stand in for a UMG widget's text blocks and progress bars, placed
//! at one of nine screen anchors and stacked in the order they were made.

use unrealrs_core::{json_str, num, Vector};

/// A tone's waveform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wave {
    Sine,
    Square,
    Saw,
    Triangle,
    Noise,
}

impl Wave {
    pub fn parse(text: &str) -> Result<Wave, String> {
        Ok(match text.to_ascii_lowercase().as_str() {
            "sine" => Wave::Sine,
            "square" => Wave::Square,
            "saw" | "sawtooth" => Wave::Saw,
            "triangle" => Wave::Triangle,
            "noise" => Wave::Noise,
            _ => {
                return Err(format!(
                    "unknown wave '{text}' (sine, square, saw, triangle or noise)"
                ))
            }
        })
    }

    fn name(self) -> &'static str {
        match self {
            Wave::Sine => "sine",
            Wave::Square => "square",
            Wave::Saw => "sawtooth",
            Wave::Triangle => "triangle",
            Wave::Noise => "noise",
        }
    }
}

/// A sound: synthesised tones played one after another, or an audio file.
#[derive(Clone, Debug, PartialEq)]
pub struct SoundDef {
    pub name: String,
    pub notes: Vec<Tone>,
    /// An audio file (WAV, Ogg or MP3; the viewer decodes it): its name and
    /// bytes. Its tones are then unused.
    pub file: Option<(String, std::sync::Arc<Vec<u8>>)>,
    /// Plays again from the start when it ends (`bLooping`), until stopped.
    pub looping: bool,
}

impl SoundDef {
    /// Seconds it lasts at pitch 1, if known: a file's only if it is WAV.
    pub fn duration(&self) -> Option<f64> {
        match &self.file {
            Some((_, bytes)) => wav_duration(bytes),
            None => Some(self.notes.iter().map(|t| t.duration).sum()),
        }
    }
}

/// A WAV file's length in seconds, from its `fmt ` and `data` chunks.
pub fn wav_duration(bytes: &[u8]) -> Option<f64> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let u32_at = |i: usize| -> Option<u32> {
        Some(u32::from_le_bytes(bytes.get(i..i + 4)?.try_into().ok()?))
    };
    let mut at = 12;
    let mut byte_rate = None;
    while at + 8 <= bytes.len() {
        let id = &bytes[at..at + 4];
        let size = u32_at(at + 4)? as usize;
        if id == b"fmt " {
            byte_rate = u32_at(at + 16);
        } else if id == b"data" {
            let rate = f64::from(byte_rate.filter(|&r| r > 0)?);
            return Some(size as f64 / rate);
        }
        at += 8 + size + (size & 1);
    }
    None
}

/// A sound playing that game code can stop (`UAudioComponent`, from
/// `SpawnSound2D` or `SpawnSoundAtLocation`).
#[derive(Clone, Debug, PartialEq)]
pub struct ActiveSound {
    pub id: u32,
    pub sound: String,
    pub location: Option<Vector>,
    pub volume: f64,
    pub pitch: f64,
    pub looping: bool,
    /// Seconds left, if it ends by itself.
    pub remaining: Option<f64>,
    /// Fading out (`FadeOut`): the seconds it takes, and seconds left of it.
    pub fade: Option<(f64, f64)>,
}

/// One tone of a sound.
#[derive(Clone, Debug, PartialEq)]
pub struct Tone {
    pub wave: Wave,
    /// Hz at the start and at the end (an exponential sweep).
    pub freq: f64,
    pub freq_end: f64,
    /// Seconds.
    pub duration: f64,
    /// Seconds to full volume; the rest of the tone decays.
    pub attack: f64,
    /// 0 to 1.
    pub volume: f64,
}

impl Tone {
    const fn new(wave: Wave, freq: f64, freq_end: f64, duration: f64, volume: f64) -> Tone {
        Tone {
            wave,
            freq,
            freq_end,
            duration,
            attack: 0.005,
            volume,
        }
    }
}

/// The sounds every world has: `(name, tones)`.
pub const BUILTIN_SOUNDS: &[(&str, &[Tone])] = &[
    (
        "Coin",
        &[
            Tone::new(Wave::Square, 988.0, 988.0, 0.07, 0.25),
            Tone::new(Wave::Square, 1319.0, 1319.0, 0.2, 0.25),
        ],
    ),
    ("Jump", &[Tone::new(Wave::Square, 260.0, 620.0, 0.16, 0.22)]),
    ("Shoot", &[Tone::new(Wave::Saw, 900.0, 180.0, 0.14, 0.2)]),
    ("Hit", &[Tone::new(Wave::Noise, 400.0, 120.0, 0.12, 0.4)]),
    (
        "Explosion",
        &[Tone::new(Wave::Noise, 200.0, 40.0, 0.7, 0.6)],
    ),
    ("Click", &[Tone::new(Wave::Sine, 1200.0, 1200.0, 0.03, 0.3)]),
    ("Pickup", &[Tone::new(Wave::Sine, 520.0, 1040.0, 0.15, 0.3)]),
    (
        "PowerUp",
        &[Tone::new(Wave::Triangle, 300.0, 1200.0, 0.5, 0.3)],
    ),
    (
        "Win",
        &[
            Tone::new(Wave::Square, 523.0, 523.0, 0.12, 0.22),
            Tone::new(Wave::Square, 659.0, 659.0, 0.12, 0.22),
            Tone::new(Wave::Square, 784.0, 784.0, 0.12, 0.22),
            Tone::new(Wave::Square, 1047.0, 1047.0, 0.35, 0.22),
        ],
    ),
    (
        "Lose",
        &[
            Tone::new(Wave::Square, 392.0, 392.0, 0.18, 0.22),
            Tone::new(Wave::Square, 330.0, 330.0, 0.18, 0.22),
            Tone::new(Wave::Square, 262.0, 196.0, 0.5, 0.22),
        ],
    ),
];

/// A sound played this run.
#[derive(Clone, Debug, PartialEq)]
pub struct SoundPlay {
    /// Counts up from 1 over the world's life, so a viewer plays each once.
    pub seq: u64,
    pub frame: u64,
    pub sound: String,
    /// `PlaySoundAtLocation`'s location; `None` for `PlaySound2D`.
    pub location: Option<Vector>,
    pub volume: f64,
    pub pitch: f64,
}

/// Where on screen a widget sits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Anchor {
    TopLeft,
    Top,
    TopRight,
    Left,
    Center,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}

impl Anchor {
    pub const NAMES: [&'static str; 9] = [
        "top-left",
        "top",
        "top-right",
        "left",
        "center",
        "right",
        "bottom-left",
        "bottom",
        "bottom-right",
    ];
    const ALL: [Anchor; 9] = [
        Anchor::TopLeft,
        Anchor::Top,
        Anchor::TopRight,
        Anchor::Left,
        Anchor::Center,
        Anchor::Right,
        Anchor::BottomLeft,
        Anchor::Bottom,
        Anchor::BottomRight,
    ];

    pub fn parse(text: &str) -> Result<Anchor, String> {
        let t = text.to_ascii_lowercase().replace(['_', ' '], "-");
        let t = if t == "centre" {
            "center".to_string()
        } else {
            t
        };
        Self::NAMES
            .iter()
            .position(|n| *n == t)
            .map(|i| Self::ALL[i])
            .ok_or_else(|| format!("unknown anchor '{text}' ({})", Self::NAMES.join(", ")))
    }

    pub fn name(self) -> &'static str {
        Self::NAMES[Self::ALL.iter().position(|a| *a == self).unwrap_or(0)]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WidgetKind {
    /// A text block.
    Text,
    /// A progress bar, `percent` full.
    Bar,
    /// A button showing `text`; clicked, it raises `WidgetClicked(Name)` on
    /// the actor that made it (a UMG button's `OnClicked`).
    Button,
    /// A picture (`UImage`): one of the scene's `image` files.
    Image,
    /// A box holding other widgets in a row or a column (`UHorizontalBox`,
    /// `UVerticalBox`); a widget goes in one by its `parent`.
    Panel,
}

impl WidgetKind {
    pub fn name(self) -> &'static str {
        match self {
            WidgetKind::Text => "text",
            WidgetKind::Bar => "bar",
            WidgetKind::Button => "button",
            WidgetKind::Image => "image",
            WidgetKind::Panel => "panel",
        }
    }

    pub fn parse(text: &str) -> Result<WidgetKind, String> {
        Ok(match text {
            "text" => WidgetKind::Text,
            "bar" => WidgetKind::Bar,
            "button" => WidgetKind::Button,
            "image" => WidgetKind::Image,
            "panel" => WidgetKind::Panel,
            _ => {
                return Err(format!(
                    "widget kind is text, bar, button, image or panel, got '{text}'"
                ))
            }
        })
    }
}

/// An on-screen widget.
#[derive(Clone, Debug, PartialEq)]
pub struct Widget {
    pub name: String,
    pub kind: WidgetKind,
    pub anchor: Anchor,
    pub text: String,
    /// A bar's fill, 0 to 1.
    pub percent: f64,
    /// `rrggbb`, or `None` for the default.
    pub color: Option<String>,
    pub visible: bool,
    /// For a button, the actor told when it is clicked.
    pub owner: Option<crate::world::ActorId>,
    /// For an image, the `image` it shows.
    pub image: Option<String>,
    /// Width and height in pixels, if set.
    pub size: Option<(f64, f64)>,
    /// The panel it sits in; `None` stacks it at its anchor.
    pub parent: Option<String>,
    /// For a panel, whether it lays its widgets out in a row (else a column).
    pub row: bool,
}

/// A world's sounds and widgets.
#[derive(Clone, Debug, Default)]
pub struct Presentation {
    /// Sounds defined with the `sound` command (built-ins are not listed).
    pub sounds: Vec<SoundDef>,
    /// The latest sounds played, at most [`Presentation::KEPT`], oldest first.
    pub played: Vec<SoundPlay>,
    next_seq: u64,
    pub widgets: Vec<Widget>,
    /// Counts the `sound` definitions made, so a viewer knows to fetch them again.
    pub sounds_version: u64,
    /// The sounds playing that can be stopped, oldest first.
    pub active: Vec<ActiveSound>,
    /// Images widgets may show: each one's name, file and bytes.
    pub images: Vec<(String, String, std::sync::Arc<Vec<u8>>)>,
    next_active: u32,
    /// The game wants the mouse cursor shown (`bShowMouseCursor`), as for a
    /// menu: the play page lets go of the mouse so its buttons can be clicked.
    pub show_cursor: bool,
}

impl Presentation {
    /// Carries on numbering from `before`, the presentation of a world this one
    /// replaces (a restarted level), so a viewer that has heard `before`'s
    /// sounds hears this one's, and fetches its sound definitions again.
    pub fn continue_from(&mut self, before: &Presentation) {
        self.next_seq = self.next_seq.max(before.next_seq);
        self.sounds_version = self.sounds_version.max(before.sounds_version + 1);
    }

    /// How many played sounds are kept for viewers to catch up on.
    pub const KEPT: usize = 64;

    pub fn knows_sound(&self, name: &str) -> bool {
        BUILTIN_SOUNDS
            .iter()
            .any(|(n, _)| n.eq_ignore_ascii_case(name))
            || self
                .sounds
                .iter()
                .any(|s| s.name.eq_ignore_ascii_case(name))
    }

    /// Defines (or redefines) a sound.
    pub fn define_sound(&mut self, def: SoundDef) {
        self.sounds
            .retain(|s| !s.name.eq_ignore_ascii_case(&def.name));
        self.sounds.push(def);
        self.sounds_version += 1;
    }

    pub fn play(
        &mut self,
        frame: u64,
        sound: &str,
        location: Option<Vector>,
        volume: f64,
        pitch: f64,
    ) -> Result<u64, String> {
        if !self.knows_sound(sound) {
            return Err(self.unknown(sound));
        }
        self.next_seq += 1;
        self.played.push(SoundPlay {
            seq: self.next_seq,
            frame,
            sound: sound.to_string(),
            location,
            volume: volume.clamp(0.0, 4.0),
            pitch: pitch.clamp(0.1, 8.0),
        });
        let excess = self.played.len().saturating_sub(Self::KEPT);
        self.played.drain(..excess);
        Ok(self.next_seq)
    }

    pub fn widget(&self, name: &str) -> Option<&Widget> {
        self.widgets.iter().find(|w| w.name == name)
    }

    /// The named widget, made with `kind` at `anchor` (default top-left) if
    /// it does not exist. An existing widget keeps its kind; an anchor given
    /// moves it.
    pub fn widget_mut(
        &mut self,
        name: &str,
        kind: WidgetKind,
        anchor: Option<Anchor>,
    ) -> &mut Widget {
        let index = match self.widgets.iter().position(|w| w.name == name) {
            Some(i) => i,
            None => {
                self.widgets.push(Widget {
                    name: name.to_string(),
                    kind,
                    anchor: Anchor::TopLeft,
                    text: String::new(),
                    percent: 0.0,
                    color: None,
                    visible: true,
                    owner: None,
                    image: None,
                    size: None,
                    parent: None,
                    row: false,
                });
                self.widgets.len() - 1
            }
        };
        let w = &mut self.widgets[index];
        if let Some(a) = anchor {
            w.anchor = a;
        }
        w
    }

    /// Removes a widget, and the widgets inside it if it is a panel.
    pub fn remove_widget(&mut self, name: &str) -> bool {
        let before = self.widgets.len();
        let mut gone = vec![name.to_string()];
        while let Some(n) = gone.pop() {
            let children: Vec<String> = self
                .widgets
                .iter()
                .filter(|w| w.parent.as_deref() == Some(n.as_str()))
                .map(|w| w.name.clone())
                .collect();
            self.widgets.retain(|w| w.name != n);
            gone.extend(children);
        }
        self.widgets.len() != before
    }

    /// Puts a widget in a panel, or back at its anchor with `None`.
    pub fn set_parent(&mut self, name: &str, parent: Option<&str>) -> Result<(), String> {
        if self.widget(name).is_none() {
            return Err(format!("no widget '{name}'"));
        }
        if let Some(p) = parent {
            match self.widget(p) {
                Some(w) if w.kind == WidgetKind::Panel => {}
                Some(_) => return Err(format!("widget '{p}' is not a panel")),
                None => return Err(format!("no widget '{p}'")),
            }
            // Not inside itself.
            let mut at = Some(p.to_string());
            while let Some(a) = at {
                if a == name {
                    return Err(format!("'{name}' cannot go inside itself"));
                }
                at = self.widget(&a).and_then(|w| w.parent.clone());
            }
        }
        if let Some(w) = self.widgets.iter_mut().find(|w| w.name == name) {
            w.parent = parent.map(str::to_string);
        }
        Ok(())
    }

    /// Defines (or redefines) an image a widget may show.
    pub fn define_image(&mut self, name: &str, file: &str, bytes: std::sync::Arc<Vec<u8>>) {
        self.images
            .retain(|(n, _, _)| !n.eq_ignore_ascii_case(name));
        self.images
            .push((name.to_string(), file.to_string(), bytes));
    }

    pub fn knows_image(&self, name: &str) -> bool {
        self.images
            .iter()
            .any(|(n, _, _)| n.eq_ignore_ascii_case(name))
    }

    /// An image's file name and bytes, for a viewer.
    pub fn image_file(&self, name: &str) -> Option<(String, std::sync::Arc<Vec<u8>>)> {
        self.images
            .iter()
            .find(|(n, _, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, f, b)| (f.clone(), b.clone()))
    }

    /// `[{"n":name,"k":kind,"a":anchor,"t":text,"p":percent,
    /// "c":"rrggbb"|null,"v":visible},...]`, with `"i":image`, `"z":[w,h]`,
    /// `"par":panel` and `"row":true` where they are set.
    pub fn widgets_json(&self) -> String {
        let items: Vec<String> = self
            .widgets
            .iter()
            .map(|w| {
                let mut extra = String::new();
                if let Some(i) = &w.image {
                    extra.push_str(&format!(",\"i\":{}", json_str(i)));
                }
                if let Some((x, y)) = w.size {
                    extra.push_str(&format!(",\"z\":[{},{}]", num(x), num(y)));
                }
                if let Some(p) = &w.parent {
                    extra.push_str(&format!(",\"par\":{}", json_str(p)));
                }
                if w.row {
                    extra.push_str(",\"row\":true");
                }
                format!(
                    "{{\"n\":{},\"k\":\"{}\",\"a\":\"{}\",\"t\":{},\"p\":{},\"c\":{},\"v\":{}{extra}}}",
                    json_str(&w.name),
                    w.kind.name(),
                    w.anchor.name(),
                    json_str(&w.text),
                    num(w.percent),
                    w.color.as_deref().map_or("null".to_string(), json_str),
                    w.visible
                )
            })
            .collect();
        format!("[{}]", items.join(","))
    }

    /// The played sounds since `frame`, `[{"q":seq,"s":sound,"l":[x,y,z]|null,
    /// "v":volume,"p":pitch},...]`.
    pub fn played_json(&self, since_frame: u64) -> String {
        let items: Vec<String> = self
            .played
            .iter()
            .filter(|p| p.frame >= since_frame)
            .map(|p| {
                format!(
                    "{{\"q\":{},\"s\":{},\"l\":{},\"v\":{},\"p\":{}}}",
                    p.seq,
                    json_str(&p.sound),
                    p.location.map_or("null".to_string(), |l| format!(
                        "[{},{},{}]",
                        num(l.x),
                        num(l.y),
                        num(l.z)
                    )),
                    num(p.volume),
                    num(p.pitch)
                )
            })
            .collect();
        format!("[{}]", items.join(","))
    }

    fn def(&self, name: &str) -> Option<SoundDef> {
        if let Some(d) = self
            .sounds
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(name))
        {
            return Some(d.clone());
        }
        BUILTIN_SOUNDS
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(n, tones)| SoundDef {
                name: (*n).to_string(),
                notes: tones.to_vec(),
                file: None,
                looping: false,
            })
    }

    /// The bytes of a sound's audio file, for a viewer.
    pub fn audio_file(&self, name: &str) -> Option<(String, std::sync::Arc<Vec<u8>>)> {
        self.sounds
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(name))
            .and_then(|s| s.file.clone())
    }

    /// Starts a sound that can be stopped (`SpawnSound2D`,
    /// `SpawnSoundAtLocation`). Returns its id.
    pub fn spawn(
        &mut self,
        sound: &str,
        location: Option<Vector>,
        volume: f64,
        pitch: f64,
    ) -> Result<u32, String> {
        let def = self.def(sound).ok_or_else(|| self.unknown(sound))?;
        let pitch = pitch.clamp(0.1, 8.0);
        self.next_active += 1;
        let id = self.next_active;
        self.active.push(ActiveSound {
            id,
            sound: def.name.clone(),
            location,
            volume: volume.clamp(0.0, 4.0),
            pitch,
            looping: def.looping,
            remaining: if def.looping {
                None
            } else {
                def.duration().map(|d| d / pitch)
            },
            fade: None,
        });
        Ok(id)
    }

    /// Stops a spawned sound at once (`Stop`). Returns whether it was playing.
    pub fn stop(&mut self, id: u32) -> bool {
        let before = self.active.len();
        self.active.retain(|s| s.id != id);
        self.active.len() != before
    }

    /// Fades a spawned sound out over `seconds` and then stops it (`FadeOut`).
    pub fn fade_out(&mut self, id: u32, seconds: f64) -> bool {
        if seconds <= 0.0 {
            return self.stop(id);
        }
        match self.active.iter_mut().find(|s| s.id == id) {
            Some(s) => {
                s.fade = Some((seconds, seconds));
                true
            }
            None => false,
        }
    }

    pub fn is_playing(&self, id: u32) -> bool {
        self.active.iter().any(|s| s.id == id)
    }

    /// Ends the spawned sounds that have run out or faded.
    pub fn tick_sounds(&mut self, dt: f64) {
        for s in &mut self.active {
            if let Some(r) = &mut s.remaining {
                *r -= dt;
            }
            if let Some((_, left)) = &mut s.fade {
                *left -= dt;
            }
        }
        self.active.retain(|s| {
            s.remaining.is_none_or(|r| r > 1e-9) && s.fade.is_none_or(|(_, left)| left > 1e-9)
        });
    }

    /// The spawned sounds playing: `[{"i":id,"s":sound,"l":[x,y,z]|null,
    /// "v":volume,"p":pitch,"o":looping,"f":[fade seconds, left]|null},...]`.
    pub fn active_json(&self) -> String {
        let items: Vec<String> = self
            .active
            .iter()
            .map(|s| {
                format!(
                    "{{\"i\":{},\"s\":{},\"l\":{},\"v\":{},\"p\":{},\"o\":{},\"f\":{}}}",
                    s.id,
                    json_str(&s.sound),
                    s.location.map_or("null".to_string(), |l| l.to_json()),
                    num(s.volume),
                    num(s.pitch),
                    s.looping,
                    s.fade.map_or("null".to_string(), |(d, l)| format!(
                        "[{},{}]",
                        num(d),
                        num(l)
                    ))
                )
            })
            .collect();
        format!("[{}]", items.join(","))
    }

    fn unknown(&self, sound: &str) -> String {
        format!(
            "unknown sound '{sound}' (define it with the sound command, or use one of {})",
            BUILTIN_SOUNDS
                .iter()
                .map(|(n, _)| *n)
                .collect::<Vec<_>>()
                .join(", ")
        )
    }

    /// Every sound a viewer may be asked to play, built-in and defined:
    /// `{"Name":[{"w":wave,"f":hz,"e":end hz,"d":seconds,"a":attack,"v":volume},...],...}`,
    /// or for an audio file `{"Name":{"u":"/audio?s=Name","o":looping},...}`.
    pub fn sounds_json(&self) -> String {
        let tone = |t: &Tone| {
            format!(
                "{{\"w\":\"{}\",\"f\":{},\"e\":{},\"d\":{},\"a\":{},\"v\":{}}}",
                t.wave.name(),
                num(t.freq),
                num(t.freq_end),
                num(t.duration),
                num(t.attack),
                num(t.volume)
            )
        };
        let mut items: Vec<String> = BUILTIN_SOUNDS
            .iter()
            .filter(|(n, _)| !self.sounds.iter().any(|s| s.name.eq_ignore_ascii_case(n)))
            .map(|(n, tones)| {
                let t: Vec<String> = tones.iter().map(tone).collect();
                format!("{}:[{}]", json_str(n), t.join(","))
            })
            .collect();
        for s in &self.sounds {
            if s.file.is_some() {
                items.push(format!(
                    "{}:{{\"u\":{},\"o\":{}}}",
                    json_str(&s.name),
                    json_str(&format!("/audio?s={}", s.name)),
                    s.looping
                ));
                continue;
            }
            let t: Vec<String> = s.notes.iter().map(tone).collect();
            items.push(format!("{}:[{}]", json_str(&s.name), t.join(",")));
        }
        format!("{{{}}}", items.join(","))
    }
}

/// The `sound <Name> [wave=..] [freq=..] [to=..] [dur=..] [attack=..]
/// [vol=..] [then ...]` command: each `then` starts the next tone, which
/// begins as a copy of the one before. `file=` and `loop=` are taken out
/// before (see `sound_options`).
pub fn parse_sound(name: &str, words: &[&str]) -> Result<SoundDef, String> {
    let mut notes = Vec::new();
    let mut tone = Tone::new(Wave::Sine, 440.0, 440.0, 0.2, 0.3);
    let mut end_set = false;
    let number = |k: &str, v: &str| {
        v.parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .ok_or_else(|| format!("sound: {k} must be a number, got '{v}'"))
    };
    for word in words {
        if *word == "then" {
            if !end_set {
                tone.freq_end = tone.freq;
            }
            notes.push(tone.clone());
            end_set = false;
            continue;
        }
        let (k, v) = word
            .split_once('=')
            .ok_or_else(|| format!("sound: expected key=value or then, got '{word}'"))?;
        match k {
            "wave" => tone.wave = Wave::parse(v)?,
            "freq" => tone.freq = number(k, v)?.clamp(20.0, 20000.0),
            "to" => {
                tone.freq_end = number(k, v)?.clamp(20.0, 20000.0);
                end_set = true;
            }
            "dur" => tone.duration = number(k, v)?.clamp(0.01, 10.0),
            "attack" => tone.attack = number(k, v)?.clamp(0.0, 10.0),
            "vol" => tone.volume = number(k, v)?.clamp(0.0, 1.0),
            _ => {
                return Err(format!(
                    "sound: unknown option '{k}' (wave, freq, to, dur, attack, vol)"
                ))
            }
        }
    }
    if !end_set {
        tone.freq_end = tone.freq;
    }
    notes.push(tone);
    Ok(SoundDef {
        name: name.to_string(),
        notes,
        file: None,
        looping: false,
    })
}

/// Splits `file=` and `loop=` off a `sound` line's words.
pub fn sound_options<'a>(words: &[&'a str]) -> (Option<&'a str>, bool, Vec<&'a str>) {
    let mut file = None;
    let mut looping = false;
    let mut rest = Vec::new();
    for w in words {
        match w.split_once('=') {
            Some(("file", f)) => file = Some(f),
            Some(("loop", v)) => looping = v == "true",
            _ => rest.push(*w),
        }
    }
    (file, looping, rest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sounds_are_defined_played_and_kept_briefly() {
        let mut p = Presentation::default();
        assert!(p.knows_sound("coin"));
        assert!(p.play(1, "Boom", None, 1.0, 1.0).is_err());
        let def = parse_sound(
            "Boom",
            &[
                "wave=noise",
                "freq=300",
                "to=50",
                "dur=1",
                "then",
                "vol=0.1",
            ],
        )
        .unwrap();
        assert_eq!(def.notes.len(), 2);
        assert_eq!(def.notes[0].freq_end, 50.0);
        assert_eq!(def.notes[1].volume, 0.1);
        assert_eq!(def.notes[1].wave, Wave::Noise);
        p.define_sound(def);
        assert_eq!(p.play(1, "Boom", Some(Vector::ZERO), 1.0, 1.0), Ok(1));
        assert!(p.sounds_json().contains("\"Boom\":[{\"w\":\"noise\""));
        for f in 0..100 {
            p.play(f, "Coin", None, 1.0, 1.0).unwrap();
        }
        assert_eq!(p.played.len(), Presentation::KEPT);
        assert_eq!(p.played.last().map(|s| s.seq), Some(101));
        assert!(p
            .played_json(99)
            .starts_with("[{\"q\":101,\"s\":\"Coin\",\"l\":null"));
        assert_eq!(p.sounds_version, 1);
        assert!(parse_sound("X", &["wave=bell"]).is_err());
    }

    #[test]
    fn widgets_are_made_on_first_use_and_keep_their_kind() {
        let mut p = Presentation::default();
        p.widget_mut("Score", WidgetKind::Text, None).text = "3".into();
        p.widget_mut("Health", WidgetKind::Bar, Some(Anchor::BottomLeft))
            .percent = 0.5;
        p.widget_mut("Score", WidgetKind::Bar, Some(Anchor::Top))
            .text = "4".into();
        let score = p.widget("Score").unwrap();
        assert_eq!(
            (score.kind, score.anchor, score.text.as_str()),
            (WidgetKind::Text, Anchor::Top, "4")
        );
        assert_eq!(Anchor::parse("Bottom_Right"), Ok(Anchor::BottomRight));
        assert!(Anchor::parse("middle").is_err());
        assert!(p.widgets_json().contains("{\"n\":\"Health\",\"k\":\"bar\",\"a\":\"bottom-left\",\"t\":\"\",\"p\":0.5,\"c\":null,\"v\":true}"));
        assert!(p.remove_widget("Score") && !p.remove_widget("Score"));
    }
}
