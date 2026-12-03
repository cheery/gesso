//! Semantic zoom tier selection with anti-flicker hysteresis.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SemanticTier {
    /// Compact badge / status pill (`screen_width < meso_px`).
    Macro,
    /// Summary card (`meso_px <= screen_width < micro_px`).
    Meso,
    /// Full interactive workspace card (`screen_width >= micro_px`).
    Micro,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SemanticZoomConfig {
    /// Nominal screen-width threshold (px) between `Macro` and `Meso`.
    pub meso_px: f64,
    /// Nominal screen-width threshold (px) between `Meso` and `Micro`.
    pub micro_px: f64,
    /// Half-band hysteresis margin (px) around each threshold to prevent flicker.
    pub hysteresis_px: f64,
}

impl Default for SemanticZoomConfig {
    fn default() -> Self {
        Self {
            meso_px: 160.0,
            micro_px: 420.0,
            hysteresis_px: 16.0,
        }
    }
}

impl SemanticZoomConfig {
    /// Stateless classification (used on first frame before any history exists).
    #[inline]
    pub fn classify_initial(&self, screen_width_px: f64) -> SemanticTier {
        if screen_width_px < self.meso_px {
            SemanticTier::Macro
        } else if screen_width_px < self.micro_px {
            SemanticTier::Meso
        } else {
            SemanticTier::Micro
        }
    }

    /// Hysteretic transition from `prev` given a card's current projected screen width.
    pub fn next_tier(&self, prev: SemanticTier, screen_width_px: f64) -> SemanticTier {
        let h = self.hysteresis_px.max(0.0);
        match prev {
            SemanticTier::Macro => {
                if screen_width_px >= self.micro_px + h {
                    SemanticTier::Micro
                } else if screen_width_px >= self.meso_px + h {
                    SemanticTier::Meso
                } else {
                    SemanticTier::Macro
                }
            }
            SemanticTier::Meso => {
                if screen_width_px >= self.micro_px + h {
                    SemanticTier::Micro
                } else if screen_width_px <= self.meso_px - h {
                    SemanticTier::Macro
                } else {
                    SemanticTier::Meso
                }
            }
            SemanticTier::Micro => {
                if screen_width_px <= self.meso_px - h {
                    SemanticTier::Macro
                } else if screen_width_px <= self.micro_px - h {
                    SemanticTier::Meso
                } else {
                    SemanticTier::Micro
                }
            }
        }
    }
}

/// Per-card stateful semantic zoom tracker.
#[derive(Debug, Clone, Copy)]
pub struct SemanticZoomTracker {
    config: SemanticZoomConfig,
    current: Option<SemanticTier>,
}

impl SemanticZoomTracker {
    pub const fn new(config: SemanticZoomConfig) -> Self {
        Self {
            config,
            current: None,
        }
    }

    pub fn update(&mut self, screen_width_px: f64) -> SemanticTier {
        let next = match self.current {
            None => self.config.classify_initial(screen_width_px),
            Some(prev) => self.config.next_tier(prev, screen_width_px),
        };
        self.current = Some(next);
        next
    }

    pub fn current(&self) -> Option<SemanticTier> {
        self.current
    }

    pub fn reset(&mut self) {
        self.current = None;
    }
}
