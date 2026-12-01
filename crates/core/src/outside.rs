//! Changes made to the selected draft's file outside the editor while the
//! user has edits that aren't saved yet, and the question of which version
//! to keep.

use crate::session::Epoch;
use serde::{Deserialize, Serialize};

/// Asks the user whether to use the version on disk or keep their edits.
/// Answered with [`Session::answer`](crate::session::Session::answer), which
/// ignores the answer once it no longer applies.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    pub(crate) epoch: Epoch,
    pub(crate) id: String,
    /// The file's text when the question was asked.
    pub(crate) disk: String,
}

impl Question {
    /// The selection the question belongs to, which an answer is checked
    /// against.
    pub fn epoch(&self) -> Epoch {
        self.epoch
    }

    /// What an answer names to refer to this question.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The file's text when the question was asked.
    pub fn disk(&self) -> &str {
        &self.disk
    }
}

/// The user's answer to a [`Question`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Choice {
    /// Replace the editor's text with the file's.
    UseNew,
    /// Save the editor's text over the file's.
    KeepMine,
    /// Closed without choosing.
    Dismissed,
}
