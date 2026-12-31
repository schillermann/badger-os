#![forbid(unsafe_code)]

use core::fmt;

/// Structured lifecycle state reported by a sandboxed application to the trusted Desktop Shell.
///
/// Encodes losslessly into a single 64-bit IPC register word (`word[7:0]` = tag,
/// `word[23:8]` = `done`, `word[39:24]` = `total`) so status updates travel with zero heap
/// allocation inside Badger OS's 6-register `WireFrame`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskStatus {
    /// Task is open and ready with no active background work.
    Idle,
    /// Task is actively working, optionally reporting completed vs. total subtasks.
    InProgress {
        /// Number of completed subtasks.
        done: u16,
        /// Total number of subtasks (`0` if indeterminate).
        total: u16,
    },
    /// Task is paused and waiting for user input or confirmation.
    PendingInput,
    /// Background task completed cleanly.
    Done,
    /// Task encountered a failure requiring user attention.
    Error,
}

impl TaskStatus {
    const TAG_IDLE: u64 = 0;
    const TAG_IN_PROGRESS: u64 = 1;
    const TAG_PENDING_INPUT: u64 = 2;
    const TAG_DONE: u64 = 3;
    const TAG_ERROR: u64 = 4;

    /// Returns `true` when the task requires user attention (`Error` or `PendingInput`).
    #[must_use]
    pub const fn needs_attention(self) -> bool {
        matches!(self, Self::Error | Self::PendingInput)
    }

    /// Encodes this status into a single 64-bit IPC register word.
    #[must_use]
    pub const fn to_register(self) -> u64 {
        match self {
            Self::Idle => Self::TAG_IDLE,
            Self::InProgress { done, total } => {
                Self::TAG_IN_PROGRESS | ((done as u64) << 8) | ((total as u64) << 24)
            }
            Self::PendingInput => Self::TAG_PENDING_INPUT,
            Self::Done => Self::TAG_DONE,
            Self::Error => Self::TAG_ERROR,
        }
    }

    /// Decodes a 64-bit IPC register word back into a [`TaskStatus`].
    ///
    /// Returns `None` if the tag byte is unrecognized or reserved upper bits are set.
    #[must_use]
    pub const fn from_register(word: u64) -> Option<Self> {
        let tag = word & 0xFF;
        let upper = word >> 40;
        if upper != 0 {
            return None;
        }
        match tag {
            Self::TAG_IDLE if (word >> 8) == 0 => Some(Self::Idle),
            Self::TAG_IN_PROGRESS => {
                let done = ((word >> 8) & 0xFFFF) as u16;
                let total = ((word >> 24) & 0xFFFF) as u16;
                Some(Self::InProgress { done, total })
            }
            Self::TAG_PENDING_INPUT if (word >> 8) == 0 => Some(Self::PendingInput),
            Self::TAG_DONE if (word >> 8) == 0 => Some(Self::Done),
            Self::TAG_ERROR if (word >> 8) == 0 => Some(Self::Error),
            _ => None,
        }
    }

    /// Compact single-character glyph suitable for narrow status rails.
    #[must_use]
    pub const fn glyph(self) -> &'static str {
        match self {
            Self::Idle => "·",
            Self::InProgress { .. } => "●",
            Self::PendingInput => "◐",
            Self::Done => "✓",
            Self::Error => "!",
        }
    }
}

impl fmt::Display for TaskStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Idle => f.write_str("Idle"),
            Self::InProgress { done, total } if total > 0 => {
                write!(f, "In Progress ({done}/{total})")
            }
            Self::InProgress { .. } => f.write_str("In Progress"),
            Self::PendingInput => f.write_str("Pending input"),
            Self::Done => f.write_str("Done"),
            Self::Error => f.write_str("Error"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_every_task_status_variant() {
        let cases = [
            TaskStatus::Idle,
            TaskStatus::InProgress { done: 0, total: 0 },
            TaskStatus::InProgress { done: 3, total: 5 },
            TaskStatus::InProgress {
                done: u16::MAX,
                total: u16::MAX,
            },
            TaskStatus::PendingInput,
            TaskStatus::Done,
            TaskStatus::Error,
        ];
        for status in cases {
            let raw = status.to_register();
            assert_eq!(TaskStatus::from_register(raw), Some(status));
        }
    }

    #[test]
    fn rejects_invalid_tags_and_corrupted_reserved_bits() {
        assert_eq!(TaskStatus::from_register(99), None);
        assert_eq!(TaskStatus::from_register(1 << 40), None);
        assert_eq!(TaskStatus::from_register((1 << 8) | 3), None);
    }

    #[test]
    fn identifies_attention_states() {
        assert!(!TaskStatus::Idle.needs_attention());
        assert!(!TaskStatus::InProgress { done: 2, total: 5 }.needs_attention());
        assert!(TaskStatus::PendingInput.needs_attention());
        assert!(!TaskStatus::Done.needs_attention());
        assert!(TaskStatus::Error.needs_attention());
    }
}
