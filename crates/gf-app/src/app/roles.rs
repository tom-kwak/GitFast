//! The roles an agent can be started with (docs/AI_INTEGRATION.md §13): those
//! that come with gf and the user's own. Only this module knows where the
//! user's are kept, so that they can move.

use std::time::{SystemTime, UNIX_EPOCH};

use gf_agent::role::{self, Role};
use gf_config::SavedRole;

use super::App;

impl App {
    /// Every role: those that come with gf, then the user's.
    pub(super) fn roles(&self) -> Vec<Role> {
        let saved = self.settings.roles.iter().map(|saved| Role {
            id: saved.id.clone(),
            name: saved.name.clone(),
            instructions: saved.instructions.clone(),
        });
        role::builtin().chain(saved).collect()
    }

    /// The role `id`, if it is still there.
    pub(super) fn role(&self, id: &str) -> Option<Role> {
        self.roles().into_iter().find(|role| role.id == id)
    }

    /// Saves a new role (`id` is `None`), or one of the user's under its id.
    /// The caller has checked the name and the instructions. A role that
    /// comes with gf stays as it is: it is saved as a new one.
    pub(super) fn save_role(&mut self, id: Option<&str>, name: &str, instructions: &str) -> Role {
        let id = id
            .filter(|id| !role::is_builtin(id))
            .map_or_else(|| self.new_role_id(), str::to_owned);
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
        match self.settings.roles.iter_mut().find(|r| r.id == saved.id) {
            Some(old) => *old = saved,
            None => self.settings.roles.push(saved),
        }
        self.save_settings();
        role
    }

    /// Takes the user's role `id` off the list.
    pub(super) fn delete_role(&mut self, id: &str) {
        self.settings.roles.retain(|role| role.id != id);
        self.save_settings();
    }

    /// An id no role has had: sessions remember roles by theirs.
    fn new_role_id(&self) -> String {
        let mut n = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        while self
            .settings
            .roles
            .iter()
            .any(|r| r.id == format!("r{n:x}"))
        {
            n += 1;
        }
        format!("r{n:x}")
    }
}
