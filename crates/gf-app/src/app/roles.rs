//! The roles an agent can be started with (docs/AI_INTEGRATION.md §13): gf's
//! samples and the user's own. Only this module knows how they are kept: a
//! sample is stored once the user changes it, under its id, and one the user
//! deleted is remembered as gone.

use std::time::{SystemTime, UNIX_EPOCH};

use gf_agent::role::{self, Role};

use super::App;
use crate::app_state::SavedRole;

impl App {
    /// Every role: the samples that are left, then the others.
    pub(super) fn roles(&self) -> Vec<Role> {
        let saved = || {
            self.state.roles.iter().map(|saved| Role {
                id: saved.id.clone(),
                name: saved.name.clone(),
                instructions: saved.instructions.clone(),
            })
        };
        let gone = &self.state.deleted_samples;
        role::samples()
            .filter_map(|sample| {
                let own = saved().find(|role| role.id == sample.id);
                own.or_else(|| (!gone.contains(&sample.id)).then_some(sample))
            })
            .chain(saved().filter(|role| !role::is_sample(&role.id)))
            .collect()
    }

    /// The role `id`, if it is still there.
    pub(super) fn role(&self, id: &str) -> Option<Role> {
        self.roles().into_iter().find(|role| role.id == id)
    }

    /// Saves a new role (`id` is `None`), or one that is there under its id.
    /// The caller has checked the name and the instructions.
    pub(super) fn save_role(&mut self, id: Option<&str>, name: &str, instructions: &str) -> Role {
        let id = id.map_or_else(|| self.new_role_id(), str::to_owned);
        let saved = SavedRole {
            id,
            name: name.trim().to_owned(),
            instructions: instructions.trim().to_owned(),
        };
        let role = Role {
            id: saved.id.clone(),
            name: saved.name.clone(),
            instructions: saved.instructions.clone(),
        };
        self.state.save_role(saved);
        role
    }

    /// Takes the role `id` off the list.
    pub(super) fn delete_role(&mut self, id: &str) {
        self.state.delete_role(id);
    }

    /// An id no role has had: sessions remember roles by theirs.
    fn new_role_id(&self) -> String {
        let mut n = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        while self.state.roles.iter().any(|r| r.id == format!("r{n:x}")) {
            n += 1;
        }
        format!("r{n:x}")
    }
}
