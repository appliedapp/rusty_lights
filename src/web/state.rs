// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 appliedappliance GmbH
//! Settings shown in the web UI

use crate::config::Config;
use crate::effects::EffectRegistry;
use crate::engine::ConfigUpdateMsg;
use crate::layout::Layout;
use serde_json::{Value, json};

/// Current settings, sent to every client when it connects
pub struct UiState {
    effects: Vec<&'static str>,
    outputs: Vec<UiOutput>,
    smoothing: f32,
    beat_sensitivity: f32,
}

struct UiOutput {
    target: String,
    layout: Layout,
    effect: String,
    brightness: f32,
}

impl UiState {
    pub fn new(config: &Config) -> Self {
        let mut effects = EffectRegistry::new().list();
        effects.sort_unstable();

        Self {
            effects,
            outputs: config
                .resolved_outputs()
                .into_iter()
                .map(|output| UiOutput {
                    layout: output.leds.layout(),
                    target: output.target,
                    effect: output.effect.name,
                    brightness: output.effect.params.brightness.unwrap_or(1.0),
                })
                .collect(),
            smoothing: config.dsp.smoothing,
            beat_sensitivity: config.dsp.beat_sensitivity,
        }
    }

    pub fn to_json(&self) -> String {
        let outputs: Vec<Value> = self
            .outputs
            .iter()
            .map(|output| {
                json!({
                    "target": output.target,
                    "width": output.layout.width(),
                    "height": output.layout.height(),
                    "serpentine": matches!(output.layout, Layout::Matrix { serpentine: true, .. }),
                    "effect": output.effect,
                    "brightness": output.brightness,
                })
            })
            .collect();
        json!({
            "type": "state",
            "effects": self.effects,
            "outputs": outputs,
            "smoothing": self.smoothing,
            "beat_sensitivity": self.beat_sensitivity,
        })
        .to_string()
    }

    /// Apply a change requested by a client and return the messages for the
    /// engine. `effect` and `brightness` refer to the output with the index
    /// `output` (default 0). Invalid values are ignored.
    pub fn update(&mut self, request: &Value) -> Vec<ConfigUpdateMsg> {
        let mut messages = Vec::new();
        let number = |key: &str| request.get(key).and_then(Value::as_f64).map(|v| v as f32);

        let index = request.get("output").map_or(Some(0), Value::as_u64);
        if let Some(index) = index.map(|i| i as usize)
            && let Some(output) = self.outputs.get_mut(index)
        {
            if let Some(effect) = request.get("effect").and_then(Value::as_str)
                && self.effects.contains(&effect)
            {
                output.effect = effect.to_string();
                messages.push(ConfigUpdateMsg::SetEffect(index, effect.to_string()));
            }
            if let Some(brightness) = number("brightness") {
                output.brightness = brightness.clamp(0.0, 1.0);
                messages.push(ConfigUpdateMsg::SetBrightness(index, output.brightness));
            }
        }
        if let Some(smoothing) = number("smoothing") {
            self.smoothing = smoothing;
            messages.push(ConfigUpdateMsg::SetSmoothing(smoothing));
        }
        if let Some(sensitivity) = number("beat_sensitivity") {
            self.beat_sensitivity = sensitivity;
            messages.push(ConfigUpdateMsg::SetBeatSensitivity(sensitivity));
        }
        messages
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> UiState {
        let config = Config::parse(
            r#"
            [effect]
            name = "chromafreq"
            [[outputs]]
            target = "10.0.0.1"
            leds = { count = 240 }
            [[outputs]]
            target = "10.0.0.2"
            effect = "spectrogram"
            params = { brightness = 0.5 }
            leds = { layout = "matrix", width = 32, height = 8 }
            "#,
        )
        .unwrap();
        UiState::new(&config)
    }

    fn json_of(state: &UiState) -> Value {
        serde_json::from_str(&state.to_json()).unwrap()
    }

    #[test]
    fn lists_all_outputs() {
        let json = json_of(&state());
        assert_eq!(json["outputs"].as_array().unwrap().len(), 2);
        assert_eq!(json["outputs"][0]["effect"], "chromafreq");
        assert_eq!(json["outputs"][0]["width"], 240);
        assert_eq!(json["outputs"][0]["height"], 1);
        assert_eq!(json["outputs"][1]["target"], "10.0.0.2");
        assert_eq!(json["outputs"][1]["brightness"], 0.5);
        assert_eq!(json["outputs"][1]["height"], 8);
        assert_eq!(json["outputs"][1]["serpentine"], true);
        let effects = json["effects"].as_array().unwrap();
        assert!(effects.contains(&json!("spectrogram")));
    }

    #[test]
    fn changes_only_the_selected_output() {
        let mut state = state();
        let messages = state.update(&json!({"output": 1, "effect": "pulse", "brightness": 0.25}));
        assert!(matches!(
            &messages[..],
            [ConfigUpdateMsg::SetEffect(1, name), ConfigUpdateMsg::SetBrightness(1, b)]
                if name == "pulse" && *b == 0.25
        ));

        // Clients that connect later see the change
        let json = json_of(&state);
        assert_eq!(json["outputs"][0]["effect"], "chromafreq");
        assert_eq!(json["outputs"][1]["effect"], "pulse");
        assert_eq!(json["outputs"][1]["brightness"], 0.25);
    }

    #[test]
    fn ignores_invalid_requests() {
        let mut state = state();
        let before = state.to_json();
        for request in [
            json!({"output": 2, "effect": "pulse"}),
            json!({"output": -1, "brightness": 0.1}),
            json!({"output": 0, "effect": "nonexistent"}),
            json!("text"),
        ] {
            assert!(state.update(&request).is_empty(), "{}", request);
        }
        assert_eq!(state.to_json(), before);
    }
}
