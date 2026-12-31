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

/// A synthesised sound: one tone, or several played one after another.
#[derive(Clone, Debug, PartialEq)]
pub struct SoundDef {
    pub name: String,
    pub notes: Vec<Tone>,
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
            return Err(format!(
                "unknown sound '{sound}' (define it with the sound command, or use one of {})",
                BUILTIN_SOUNDS
                    .iter()
                    .map(|(n, _)| *n)
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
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

    pub fn remove_widget(&mut self, name: &str) -> bool {
        let before = self.widgets.len();
        self.widgets.retain(|w| w.name != name);
        self.widgets.len() != before
    }

    /// `[{"n":name,"k":"text"|"bar","a":anchor,"t":text,"p":percent,
    /// "c":"rrggbb"|null,"v":visible},...]`.
    pub fn widgets_json(&self) -> String {
        let items: Vec<String> = self
            .widgets
            .iter()
            .map(|w| {
                format!(
                    "{{\"n\":{},\"k\":\"{}\",\"a\":\"{}\",\"t\":{},\"p\":{},\"c\":{},\"v\":{}}}",
                    json_str(&w.name),
                    match w.kind {
                        WidgetKind::Text => "text",
                        WidgetKind::Bar => "bar",
                        WidgetKind::Button => "button",
                    },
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

    /// Every sound a viewer may be asked to play, built-in and defined:
    /// `{"Name":[{"w":wave,"f":hz,"e":end hz,"d":seconds,"a":attack,"v":volume},...],...}`.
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
            let t: Vec<String> = s.notes.iter().map(tone).collect();
            items.push(format!("{}:[{}]", json_str(&s.name), t.join(",")));
        }
        format!("{{{}}}", items.join(","))
    }
}

/// The `sound <Name> [wave=..] [freq=..] [to=..] [dur=..] [attack=..]
/// [vol=..] [then ...]` command: each `then` starts the next tone, which
/// begins as a copy of the one before.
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
    })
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
