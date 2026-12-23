use crate::layer::{Layer, LayerId};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GuideAxis {
    Horizontal,
    Vertical,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Guide {
    pub id: Uuid,
    pub axis: GuideAxis,
    pub position: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Document {
    pub id: Uuid,
    pub width: u32,
    pub height: u32,
    pub resolution: f64,
    pub active_layer_id: Option<LayerId>,
    pub guides: Vec<Guide>,
    pub layers: Vec<Layer>,
}

impl Document {
    pub fn new(width: u32, height: u32, resolution: f64) -> Self {
        Self {
            id: Uuid::new_v4(),
            width,
            height,
            resolution: if resolution > 0.0 { resolution } else { 72.0 },
            active_layer_id: None,
            guides: Vec::new(),
            layers: Vec::new(),
        }
    }

    pub fn add_layer(&mut self, layer: Layer) -> LayerId {
        let id = layer.id;
        self.layers.push(layer);
        self.active_layer_id = Some(id);
        id
    }

    pub fn active_layer(&self) -> Option<&Layer> {
        let target = self.active_layer_id?;
        self.layers.iter().find(|l| l.id == target)
    }
}

#[derive(Debug, Clone)]
pub struct HistoryEntry<T> {
    pub label: String,
    pub state: T,
}

/// Bounded undo/redo stack with optional coalescing of rapid updates.
#[derive(Debug, Clone)]
pub struct HistoryStack<T: Clone> {
    entries: Vec<HistoryEntry<T>>,
    cursor: usize,
    limit: usize,
}

impl<T: Clone> HistoryStack<T> {
    pub fn new(initial_label: impl Into<String>, initial_state: T, limit: usize) -> Self {
        Self {
            entries: vec![HistoryEntry {
                label: initial_label.into(),
                state: initial_state,
            }],
            cursor: 0,
            limit: limit.max(2),
        }
    }

    pub fn current(&self) -> &T {
        &self.entries[self.cursor].state
    }

    pub fn current_label(&self) -> &str {
        &self.entries[self.cursor].label
    }

    pub fn can_undo(&self) -> bool {
        self.cursor > 0
    }

    pub fn can_redo(&self) -> bool {
        self.cursor + 1 < self.entries.len()
    }

    pub fn push(&mut self, label: impl Into<String>, state: T) {
        self.entries.truncate(self.cursor + 1);
        self.entries.push(HistoryEntry {
            label: label.into(),
            state,
        });
        if self.entries.len() > self.limit {
            let overflow = self.entries.len() - self.limit;
            self.entries.drain(0..overflow);
        }
        self.cursor = self.entries.len() - 1;
    }

    pub fn undo(&mut self) -> Option<&T> {
        if self.can_undo() {
            self.cursor -= 1;
            Some(&self.entries[self.cursor].state)
        } else {
            None
        }
    }

    pub fn redo(&mut self) -> Option<&T> {
        if self.can_redo() {
            self.cursor += 1;
            Some(&self.entries[self.cursor].state)
        } else {
            None
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}
