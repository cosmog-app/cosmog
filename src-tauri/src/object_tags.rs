//! Object tags: S3 replaces the whole set on every write, so a save re-reads it first and never
//! overwrites a change made elsewhere.

use std::collections::HashSet;

use serde::Serialize;

use crate::error::{AppError, AppResult};
use crate::store::{ObjectStore, ObjectTag};

const MAX_TAGS: usize = 10;
const MAX_KEY: usize = 128;
const MAX_VALUE: usize = 256;

#[derive(Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TagSave {
    Saved,
    /// Someone else changed the tags since `expected` was read; nothing was written.
    Changed { current: Vec<ObjectTag> },
}

fn is_system(key: &str) -> bool {
    key.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("aws:"))
}

fn allowed(s: &str) -> bool {
    s.chars().all(|c| {
        !c.is_control() && (c.is_alphanumeric() || c.is_whitespace() || "+-=._:/@".contains(c))
    })
}

// S3 counts UTF-16 units.
fn len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// Tags already in `existing` are exempt from the per-tag rules: some providers are laxer, and an
/// odd old tag must not block editing the others.
pub fn validate(tags: &[ObjectTag], existing: &[ObjectTag]) -> AppResult<()> {
    let bad = |m: String| Err(AppError::InvalidInput(m));
    if tags.iter().filter(|t| !is_system(&t.key)).count() > MAX_TAGS {
        return bad(format!("a file can have at most {MAX_TAGS} tags"));
    }
    let mut seen = HashSet::new();
    for t in tags {
        if !seen.insert(&t.key) {
            return bad(format!("duplicate tag key \"{}\"", t.key));
        }
        if existing.contains(t) {
            continue;
        }
        if t.key.trim().is_empty() {
            return bad("tag key must not be empty".into());
        }
        if is_system(&t.key) {
            return bad("tag keys starting with \"aws:\" are reserved".into());
        }
        if len(&t.key) > MAX_KEY || len(&t.value) > MAX_VALUE {
            return bad(format!("tag \"{}\" is too long", t.key));
        }
        if !allowed(&t.key) || !allowed(&t.value) {
            return bad(format!("tag \"{}\" has characters that are not allowed", t.key));
        }
    }
    Ok(())
}

fn same(a: &[ObjectTag], b: &[ObjectTag]) -> bool {
    a.len() == b.len() && a.iter().all(|t| b.contains(t))
}

/// Replace the tags of `key` with `tags`, only if they are still `expected`.
pub async fn save(
    store: &dyn ObjectStore,
    bucket: &str,
    key: &str,
    expected: &[ObjectTag],
    tags: &[ObjectTag],
) -> AppResult<TagSave> {
    validate(tags, expected)?;
    let current = store.get_object_tagging(bucket, key).await?;
    // Also covers a retry after a write whose response was lost.
    if same(&current, tags) {
        return Ok(TagSave::Saved);
    }
    if !same(&current, expected) {
        return Ok(TagSave::Changed { current });
    }
    if tags.is_empty() {
        store.delete_object_tagging(bucket, key).await?;
    } else {
        store.put_object_tagging(bucket, key, tags).await?;
    }
    // Backblaze B2 style: the calls succeed but nothing is stored.
    match store.get_object_tagging(bucket, key).await {
        Ok(after) if same(&after, &current) => {
            Err(AppError::Unsupported("the provider accepted the tags but did not store them".into()))
        }
        _ => Ok(TagSave::Saved),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(k: &str, v: &str) -> ObjectTag {
        ObjectTag { key: k.into(), value: v.into() }
    }

    #[test]
    fn accepts_the_limits_and_refuses_one_more() {
        let ten: Vec<_> = (0..10).map(|i| tag(&format!("k{i}"), "")).collect();
        assert!(validate(&ten, &[]).is_ok());
        let mut eleven = ten.clone();
        eleven.push(tag("k10", ""));
        assert!(validate(&eleven, &[]).is_err());

        assert!(validate(&[tag(&"k".repeat(128), &"v".repeat(256))], &[]).is_ok());
        assert!(validate(&[tag(&"k".repeat(129), "")], &[]).is_err());
        assert!(validate(&[tag("k", &"v".repeat(257))], &[]).is_err());
        // Outside the BMP: one char, two UTF-16 units.
        assert!(validate(&[tag(&"\u{20000}".repeat(64), "")], &[]).is_ok());
        assert!(validate(&[tag(&"\u{20000}".repeat(65), "")], &[]).is_err());
    }

    #[test]
    fn checks_keys_and_characters() {
        assert!(validate(&[tag("Größe 名前", "a+b-c=d._:/@ 1")], &[]).is_ok());
        assert!(validate(&[tag("env", "a"), tag("Env", "b")], &[]).is_ok(), "keys are case sensitive");
        for bad in [tag("", "v"), tag("  ", "v"), tag("a&b", ""), tag("a", "x,y"), tag("a", "x\ny"), tag("aws:x", ""), tag("AWS:x", "")] {
            assert!(matches!(validate(std::slice::from_ref(&bad), &[]), Err(AppError::InvalidInput(_))), "{bad:?}");
        }
        assert!(validate(&[tag("a", "1"), tag("a", "2")], &[]).is_err());
    }

    #[test]
    fn existing_tags_may_stay_but_not_change() {
        let old = [tag("aws:made-by", "x"), tag("a&b", "1")];
        assert!(validate(&[old[0].clone(), old[1].clone(), tag("new", "1")], &old).is_ok());
        assert!(validate(&[tag("aws:made-by", "y")], &old).is_err());
    }
}
