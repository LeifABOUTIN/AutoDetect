//! Trusts a HUD value only once several frames in a row agree on it, so a
//! single misread or a frame where the HUD flickers doesn't become an event.

use std::collections::HashMap;

use crate::{profile::Profile, reader::Value};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub field: String,
    pub from: Option<Value>,
    pub to: Option<Value>,
}

pub struct Stabilizer {
    frames_needed: u32,
    /// Fields that need another number of frames.
    per_field: HashMap<String, u32>,
    slots: HashMap<String, Slot>,
}

#[derive(Default)]
struct Slot {
    trusted: Option<Value>,
    candidate: Option<Value>,
    streak: u32,
}

impl Stabilizer {
    pub fn new(frames_needed: u32) -> Self {
        Self { frames_needed: frames_needed.max(1), per_field: HashMap::new(), slots: HashMap::new() }
    }

    /// With the profile's `stable_frames`, and each field's own.
    pub fn for_profile(profile: &Profile) -> Self {
        let mut s = Self::new(profile.stable_frames);
        for field in &profile.fields {
            if let Some(n) = field.stable_frames {
                s.per_field.insert(field.id.clone(), n.max(1));
            }
        }
        s
    }

    /// Feeds one frame of readings; returns the fields whose trusted value changed.
    pub fn update(&mut self, frame: &[(String, Option<Value>)]) -> Vec<Change> {
        let mut changes = Vec::new();
        for (field, value) in frame {
            let slot = self.slots.entry(field.clone()).or_default();
            if *value == slot.candidate {
                slot.streak += 1;
            } else {
                slot.candidate = value.clone();
                slot.streak = 1;
            }
            let needed = self.per_field.get(field).copied().unwrap_or(self.frames_needed);
            if slot.streak >= needed && slot.candidate != slot.trusted {
                let from = std::mem::replace(&mut slot.trusted, slot.candidate.clone());
                changes.push(Change { field: field.clone(), from, to: slot.candidate.clone() });
            }
        }
        changes
    }

    /// The trusted value of `field`, if it currently has one.
    pub fn get(&self, field: &str) -> Option<&Value> {
        self.slots.get(field)?.trusted.as_ref()
    }

    pub fn int(&self, field: &str) -> Option<i64> {
        self.get(field)?.as_int()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(v: Option<i64>) -> Vec<(String, Option<Value>)> {
        vec![("n".to_string(), v.map(Value::Int))]
    }

    #[test]
    fn needs_agreeing_frames_and_ignores_blips() {
        let mut s = Stabilizer::new(2);
        assert!(s.update(&frame(Some(5))).is_empty());
        let changes = s.update(&frame(Some(5)));
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].to, Some(Value::Int(5)));
        assert_eq!(s.int("n"), Some(5));

        // A one-frame misread changes nothing.
        assert!(s.update(&frame(Some(8))).is_empty());
        assert!(s.update(&frame(Some(5))).is_empty());
        assert_eq!(s.int("n"), Some(5));

        // Losing the value also has to be confirmed.
        assert!(s.update(&frame(None)).is_empty());
        let changes = s.update(&frame(None));
        assert_eq!(changes[0].from, Some(Value::Int(5)));
        assert_eq!(changes[0].to, None);
        assert_eq!(s.get("n"), None);
    }

    #[test]
    fn one_frame_needed_means_immediate() {
        let mut s = Stabilizer::new(1);
        assert_eq!(s.update(&frame(Some(1))).len(), 1);
        assert!(s.update(&frame(Some(1))).is_empty());
    }
}
