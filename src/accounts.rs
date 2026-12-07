//! Who each account is to the user: the name they gave it (`[[account]]` in `accounts.toml`), whether they hid it, and
//! for a login (a Claude account, an agy Google account) whether its place is logged in as it right now.

use std::collections::BTreeMap;

use crate::config::{AccountEntry, Config};
use crate::identity::is_login;
use crate::model::Vendor;
use crate::store::{LoginMeta, State};

#[derive(Clone, Debug, Default)]
pub struct Directory {
    overrides: BTreeMap<(Vendor, String), AccountEntry>,
    logins: BTreeMap<String, LoginMeta>,
    active: BTreeMap<String, String>,
}

impl Directory {
    pub fn new(cfg: Option<&Config>, state: &State) -> Directory {
        Directory {
            overrides: cfg
                .map(|c| {
                    c.overrides
                        .iter()
                        .map(|e| ((e.vendor, e.id.clone()), e.clone()))
                        .collect()
                })
                .unwrap_or_default(),
            logins: state.logins.clone(),
            active: state.active_login.clone(),
        }
    }

    pub fn hidden(&self, vendor: Vendor, id: &str) -> bool {
        self.overrides.get(&(vendor, id.to_owned())).is_some_and(|e| e.hidden)
    }

    /// Not a login, or a login some place is on now (one account can be logged in in two folders). A login whose place
    /// was never seen counts as current; one whose place signed out does not.
    pub fn current(&self, vendor: Vendor, id: &str) -> bool {
        if !is_login(id) || self.active.values().any(|a| a == id) {
            return true;
        }
        match self.logins.get(&format!("{}|{id}", vendor.as_str())) {
            Some(m) => !self.active.contains_key(&m.scope),
            None => true,
        }
    }

    /// The name the user gave it, if any (not a login's label).
    pub fn given_name(&self, vendor: Vendor, id: &str) -> Option<String> {
        self.overrides
            .get(&(vendor, id.to_owned()))
            .and_then(|e| e.name.as_deref())
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(str::to_owned)
    }

    /// The user's name for it, else a login's label (a masked email).
    pub fn name(&self, vendor: Vendor, id: &str) -> Option<String> {
        self.given_name(vendor, id).or_else(|| self.label(vendor, id))
    }

    /// A login's own label (a masked email or display name).
    pub fn label(&self, vendor: Vendor, id: &str) -> Option<String> {
        self.logins
            .get(&format!("{}|{id}", vendor.as_str()))
            .map(|m| m.label.clone())
    }

    /// The logins seen for `vendor`: (id, what is known about it).
    pub fn logins_of(&self, vendor: Vendor) -> impl Iterator<Item = (&str, &LoginMeta)> {
        self.logins
            .iter()
            .filter(move |(_, m)| m.vendor == vendor)
            .filter_map(|(k, m)| Some((k.split_once('|')?.1, m)))
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::identity::claude_scope;

    #[test]
    fn names_hidden_and_current() {
        let cfg = Config::from_text(
            PathBuf::from("a.toml"),
            Some(
                "[agy]\nenabled = false\n\
                 [[account]]\nvendor = \"claude\"\nid = \"id:a\"\nname = \"회사\"\n\
                 [[account]]\nvendor = \"claude\"\nid = \"id:b\"\nhidden = true\n\
                 [[account]]\nvendor = \"codex\"\nid = \"c:\\\\x\"\nname = \"  \"\n",
            ),
        )
        .unwrap();
        let mut st = State::default();
        let scope = claude_scope("c:\\users\\me\\.claude");
        for (id, label) in [("id:a", "a…@x.com"), ("id:b", "b…@x.com")] {
            st.logins.insert(
                format!("claude|{id}"),
                LoginMeta {
                    vendor: Vendor::Claude,
                    label: label.into(),
                    scope: scope.clone(),
                    scopes: Default::default(),
                    seen: 1,
                },
            );
        }
        st.active_login.insert(scope, "id:b".into());
        let d = Directory::new(Some(&cfg), &st);
        assert_eq!(d.name(Vendor::Claude, "id:a").as_deref(), Some("회사"));
        assert_eq!(
            d.name(Vendor::Claude, "id:b").as_deref(),
            Some("b…@x.com"),
            "no name: its label"
        );
        assert_eq!(d.name(Vendor::Codex, "c:\\x"), None, "a blank name is no name");
        assert!(d.hidden(Vendor::Claude, "id:b") && !d.hidden(Vendor::Claude, "id:a"));
        assert!(d.current(Vendor::Claude, "id:b") && !d.current(Vendor::Claude, "id:a"));
        assert!(d.current(Vendor::Codex, "c:\\x"), "folders are always current");
        assert!(d.current(Vendor::Claude, "id:unknown"));
        assert_eq!(d.logins_of(Vendor::Claude).count(), 2);
        assert_eq!(d.logins_of(Vendor::Agy).count(), 0);
        // `a` is logged in in a second folder too: current there
        let mut two = st.clone();
        two.active_login.insert(claude_scope("d:\\work"), "id:a".into());
        assert!(Directory::new(Some(&cfg), &two).current(Vendor::Claude, "id:a"));
        // the folder signed out: neither is current
        let mut out = st.clone();
        out.active_login.insert(
            claude_scope("c:\\users\\me\\.claude"),
            crate::identity::SIGNED_OUT.into(),
        );
        let d = Directory::new(Some(&cfg), &out);
        assert!(!d.current(Vendor::Claude, "id:a") && !d.current(Vendor::Claude, "id:b"));
    }
}
