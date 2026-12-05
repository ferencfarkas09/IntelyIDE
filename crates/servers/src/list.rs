//! The `servers` list of the settings, read without losing anything.
//!
//! An entry that does not parse or no longer validates (a stricter rule, a hand edit) is **not usable** (no `ssh` is ever started with
//! it) but it is **not deleted either**: the list is rewritten on every save, so an entry that was merely left out of the in-memory
//! list would disappear from `settings.json` with the next save of another server. [`split`] sorts the raw entries, [`merge`] puts the
//! unusable ones back when the list is written, and [`Unusable::placeholder`] shows them in the list with the reason.

use crate::cfg::ServerCfg;
use crate::probe::{ServerStatus, StatusError};
use serde_json::Value;
use std::collections::HashSet;

/// An entry that is kept as it is and never used.
#[derive(Debug, Clone, PartialEq)]
pub struct Unusable {
    /// The entry exactly as it was read.
    pub raw: Value,
    /// Its `id` when it has a string one.
    pub raw_id: Option<String>,
    /// The id the UI uses for it: its own when that is a usable, unique id, otherwise `invalid-<position>`.
    pub view_id: String,
    /// Why it is not usable, safe to show.
    pub reason: String,
}

/// The raw entries, sorted.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Split {
    pub valid: Vec<ServerCfg>,
    pub unusable: Vec<Unusable>,
}

/// Sorts `raw`: an entry that parses, validates and has an id not seen before is valid; every other one is unusable (and kept).
pub fn split(raw: &[Value]) -> Split {
    let mut out = Split::default();
    let mut seen: HashSet<String> = HashSet::new();
    let mut pending: Vec<(usize, Value, Option<String>, String)> = Vec::new();
    for (i, v) in raw.iter().enumerate() {
        let raw_id = v.get("id").and_then(Value::as_str).map(str::to_string);
        match serde_json::from_value::<ServerCfg>(v.clone()) {
            Ok(c) => match c.validate() {
                Ok(()) if seen.insert(c.id.clone()) => out.valid.push(c),
                Ok(()) => pending.push((i, v.clone(), raw_id, "another entry has the same id".into())),
                Err(e) => pending.push((i, v.clone(), raw_id, e.to_string())),
            },
            Err(e) => pending.push((i, v.clone(), raw_id, format!("it cannot be read: {e}"))),
        }
    }
    for (i, raw, raw_id, reason) in pending {
        // its own id only when it is a valid one that nothing else uses (the UI addresses entries by id)
        let own = raw_id.clone().filter(|id| crate::cfg::validate_id(id).is_ok() && !seen.contains(id));
        let view_id = own.unwrap_or_else(|| format!("invalid-{i}"));
        seen.insert(view_id.clone());
        out.unusable.push(Unusable { raw, raw_id, view_id, reason });
    }
    out
}

/// Every id a new entry must not take: the id of each usable entry, and also of each **unusable** one (its own spelling and the one the UI shows).
/// An unusable entry is kept in the settings, so a new server that took its id would be written next to it, and the day the old one is repaired
/// two entries would share an id.
pub fn taken_ids(raw: &[Value]) -> HashSet<String> {
    let s = split(raw);
    let mut out: HashSet<String> = s.valid.iter().map(|c| c.id.clone()).collect();
    for u in &s.unusable {
        out.insert(u.view_id.clone());
        if let Some(id) = &u.raw_id {
            out.insert(id.clone());
        }
    }
    out
}

/// The entries to write: `valid` (the new list), then the unusable ones that were not replaced (their id is now in `valid`) and were
/// not removed on purpose (`removed` holds the ids the UI used).
pub fn merge(valid: &[ServerCfg], unusable: &[Unusable], removed: &[&str]) -> Vec<Value> {
    let mut out: Vec<Value> = valid.iter().filter_map(|c| serde_json::to_value(c).ok()).collect();
    for u in unusable {
        let replaced = u.raw_id.as_deref().is_some_and(|id| valid.iter().any(|c| c.id == id));
        if !replaced && !removed.contains(&u.view_id.as_str()) {
            out.push(u.raw.clone());
        }
    }
    out
}

fn shown(v: Option<&Value>, max: usize, fallback: &str) -> String {
    let t: String = v.and_then(Value::as_str).unwrap_or("").chars().filter(|c| !c.is_control()).take(max).collect();
    if t.trim().is_empty() {
        fallback.to_string()
    } else {
        t
    }
}

impl Unusable {
    /// What the list shows for it: a disabled entry with its name and target as text, and a status that says why it cannot be used.
    pub fn placeholder(&self) -> (ServerCfg, ServerStatus) {
        let cfg = ServerCfg {
            id: self.view_id.clone(),
            name: shown(self.raw.get("name"), 60, "(unusable entry)"),
            destination: shown(self.raw.get("destination"), 255, "-"),
            port: None,
            root: "~/work".into(),
            max_agents: 1,
            enabled: false,
            repo_paths: Default::default(),
            ..Default::default()
        };
        let status = ServerStatus {
            reachable: false,
            error: Some(StatusError {
                code: "invalid_config".into(),
                message: format!("This entry is not usable: {}", shown(Some(&Value::String(self.reason.clone())), 300, "invalid")),
                hint: Some("It is kept in settings.json and never used. Remove it and add the server again.".into()),
            }),
            ..Default::default()
        };
        (cfg, status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn good(id: &str) -> Value {
        json!({"id": id, "name": id, "destination": "h.example.com"})
    }

    #[test]
    fn invalid_and_duplicate_entries_are_sorted_out_not_lost() {
        let raw = vec![
            good("a"),
            json!({"id":"b","name":"B","destination":"-oProxyCommand=x"}),
            json!({"id":"c","name":"C"}),
            good("a"),
            json!("junk"),
            json!({"id":"../x","name":"X","destination":"h"}),
        ];
        let s = split(&raw);
        assert_eq!(s.valid.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["a"]);
        assert_eq!(s.unusable.len(), 5);
        assert_eq!(s.unusable[0].view_id, "b");
        assert!(s.unusable[0].reason.contains("destination"), "{}", s.unusable[0].reason);
        assert!(s.unusable[1].reason.contains("cannot be read"));
        // a second entry with a used id, a non-object and an id that is no id get a position
        assert_eq!(s.unusable[2].view_id, "invalid-3");
        assert_eq!(s.unusable[3].view_id, "invalid-4");
        assert_eq!(s.unusable[4].view_id, "invalid-5");
    }

    #[test]
    fn saving_another_server_keeps_every_unusable_entry_byte_for_byte() {
        let bad = json!({"id":"b","name":"B","destination":"user@-host","extra":{"x":1}});
        let junk = json!([1, 2]);
        let raw = vec![good("a"), bad.clone(), junk.clone()];
        let s = split(&raw);
        // the app saves a changed copy of "a" and a new "d"
        let mut list = s.valid.clone();
        list[0].name = "renamed".into();
        list.push(serde_json::from_value(good("d")).unwrap());
        let written = merge(&list, &s.unusable, &[]);
        assert_eq!(written.len(), 4);
        assert!(written.contains(&bad) && written.contains(&junk), "{written:?}");
        // and it is stable: reading what was written finds the same split
        let again = split(&written);
        assert_eq!(again.valid.len(), 2);
        assert_eq!(again.unusable.len(), 2);
    }

    #[test]
    fn an_entry_goes_when_it_is_removed_on_purpose_or_replaced_by_a_valid_one() {
        let bad = json!({"id":"b","name":"B","destination":"a..b"});
        let junk = json!("junk");
        let s = split(&[bad.clone(), junk.clone()]);
        assert_eq!(s.unusable[1].view_id, "invalid-1");
        assert_eq!(merge(&[], &s.unusable, &["b"]), vec![junk.clone()]);
        assert_eq!(merge(&[], &s.unusable, &["invalid-1"]), vec![bad.clone()]);
        // saved again under the same id with a valid destination: the old raw entry is replaced, not duplicated
        let fixed: ServerCfg = serde_json::from_value(good("b")).unwrap();
        assert_eq!(merge(&[fixed], &s.unusable, &[]).len(), 2);
    }

    #[test]
    fn an_unusable_entry_is_shown_as_disabled_with_the_reason_and_hostile_text_is_cleaned() {
        let s = split(&[json!({"id":"b","name":"Evil\u{1b}[31m name","destination":"-oProxyCommand=x\n"})]);
        let (cfg, st) = s.unusable[0].placeholder();
        assert!(!cfg.enabled && cfg.id == "b");
        assert!(!cfg.name.contains('\u{1b}') && !cfg.destination.contains('\n'));
        let e = st.error.unwrap();
        assert_eq!(e.code, "invalid_config");
        assert!(e.message.contains("not usable") && e.hint.unwrap().contains("kept in settings.json"));
        assert!(!st.reachable);
    }

    #[test]
    fn a_new_id_avoids_the_ids_of_unusable_entries_too() {
        let raw = vec![
            good("a"),
            json!({"id":"big","name":"B","destination":"-oProxyCommand=x"}),
            json!({"id":"Not Valid","name":"C","destination":"h"}),
            json!("junk"),
        ];
        let taken = taken_ids(&raw);
        for id in ["a", "big", "Not Valid", "invalid-2", "invalid-3"] {
            assert!(taken.contains(id), "{id}");
        }
        assert!(!taken.contains("other"));
    }
}
