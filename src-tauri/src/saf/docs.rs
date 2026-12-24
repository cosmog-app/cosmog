//! Writing inside a picked SAF tree. The provider picks the final name of anything created or
//! renamed (it adds " (1)" on a clash), so both report the name they got.

use std::io::{Error, ErrorKind, Result};
use std::path::Path;

use super::walk::{Row, MIME_DIR};

/// Blocking calls on one tree; tests use an in-memory one.
pub trait DocTree: Send + Sync {
    fn root_id(&self) -> String;
    /// Fails rather than return part of a folder.
    fn list(&self, parent_id: &str) -> Result<Vec<Row>>;
    fn find(&self, parent_id: &str, name: &str) -> Result<Option<Row>>;
    fn create(&self, parent_id: &str, mime: &str, name: &str) -> Result<Row>;
    fn write(&self, doc_id: &str, src: &Path) -> Result<()>;
    fn rename(&self, doc_id: &str, name: &str) -> Result<Row>;
    fn delete(&self, doc_id: &str) -> Result<()>;
}

/// A tree of the Android document providers.
pub struct SafTreeDocs {
    pub tree_uri: String,
}

const MIME_ANY: &str = "application/octet-stream";
const TEMP_SUFFIX: &str = ".cosmog-part";

/// Told the stamps of the file there now and of the one about to replace it; an error stops that.
pub type MayPlace<'a> = dyn Fn(Option<String>, String) -> Result<()> + 'a;

/// Stamp of a file written straight under its real name: it is whole only at this size.
pub const DIRECT: &str = "direct:";

fn find_file(tree: &dyn DocTree, parent_id: &str, name: &str) -> Result<Option<Row>> {
    let row = tree.find(parent_id, name)?;
    if row.as_ref().is_some_and(Row::is_dir) {
        return Err(Error::new(ErrorKind::AlreadyExists, format!("a folder is in the way: {name}")));
    }
    Ok(row)
}

/// Puts `src` in the folder as `name`, replacing a file of that name if `may_place` agrees. It goes
/// in under a temp name first: an app killed midway must not leave a cut-off file that looks finished.
pub fn save_file_if(tree: &dyn DocTree, parent_id: &str, name: &str, src: &Path, may_place: &MayPlace) -> Result<()> {
    find_file(tree, parent_id, name)?;
    let temp_name = format!("{name}{TEMP_SUFFIX}");
    if let Some(stale) = tree.find(parent_id, &temp_name)?.filter(|r| !r.is_dir()) {
        tree.delete(&stale.doc_id)?;
    }
    let temp = tree.create(parent_id, MIME_ANY, &temp_name)?;
    let written = tree.write(&temp.doc_id, src).and_then(|()| {
        // Looked up only now: the write may have taken long.
        let old = find_file(tree, parent_id, name)?;
        let new = tree.find(parent_id, &temp_name)?.unwrap_or_default().stamp();
        may_place(old.as_ref().map(Row::stamp), new)?;
        old.as_ref().map_or(Ok(()), |o| tree.delete(&o.doc_id))?;
        Ok(old)
    });
    let old = match written {
        Ok(old) => old,
        Err(e) => {
            let _ = tree.delete(&temp.doc_id);
            return Err(e);
        }
    };
    let saved = match tree.rename(&temp.doc_id, name) {
        Ok(r) => r,
        // Not every provider can rename: write it again under the real name.
        Err(_) => {
            let _ = tree.delete(&temp.doc_id);
            may_place(None, format!("{DIRECT}{}", std::fs::metadata(src)?.len()))?;
            let r = tree.create(parent_id, MIME_ANY, name)?;
            if let Err(e) = tree.write(&r.doc_id, src) {
                let _ = tree.delete(&r.doc_id);
                return Err(e);
            }
            r
        }
    };
    if saved.name == name {
        return Ok(());
    }
    // The replaced file is gone by now, so then the misnamed copy is the only one: keep it.
    if old.is_none() {
        let _ = tree.delete(&saved.doc_id);
    }
    Err(Error::other(format!("{name} could only be saved as {}", saved.name)))
}

/// Creates a folder with exactly this name.
pub fn create_dir(tree: &dyn DocTree, parent_id: &str, name: &str) -> Result<Row> {
    let dir = tree.create(parent_id, MIME_DIR, name)?;
    if dir.name == name {
        return Ok(dir);
    }
    let _ = tree.delete(&dir.doc_id);
    Err(Error::new(ErrorKind::AlreadyExists, format!("cannot create folder {name}")))
}

#[cfg(target_os = "android")]
mod jni_impl {
    use std::io::{Error, ErrorKind, Result};
    use std::path::Path;

    use jni::objects::{JClass, JObject, JValue};
    use jni::{JNIEnv, JavaVM};

    use super::{DocTree, SafTreeDocs};
    use crate::saf::fd::{io_err, IoFatal};
    use crate::saf::uri::{document_uri, mtime_reliable, tree_document_id};
    use crate::saf::walk::{list_docs, Listing, Row};

    const CONTRACT: &str = "android/provider/DocumentsContract";

    fn other(e: String) -> IoFatal {
        IoFatal(Error::other(e))
    }

    fn with_env<T>(f: impl FnOnce(&mut JNIEnv, &JObject) -> std::result::Result<T, IoFatal>) -> Result<T> {
        let ctx = ndk_context::android_context();
        if ctx.vm().is_null() || ctx.context().is_null() {
            return Err(Error::other("android context not initialized"));
        }
        let vm = unsafe { JavaVM::from_raw(ctx.vm().cast()) }.map_err(|e| Error::other(format!("JavaVM::from_raw: {e}")))?;
        let mut env = vm.attach_current_thread().map_err(|e| Error::other(format!("attach_current_thread: {e}")))?;
        let context = unsafe { JObject::from_raw(ctx.context().cast()) };
        env.with_local_frame(32, |env| f(env, &context)).map_err(|f| f.0)
    }

    fn doc_id(env: &mut JNIEnv, dc: &JClass, uri: &JObject) -> std::result::Result<String, IoFatal> {
        let s = env
            .call_static_method(dc, "getDocumentId", "(Landroid/net/Uri;)Ljava/lang/String;", &[JValue::Object(uri)])
            .map_err(|e| IoFatal(io_err(env, "getDocumentId", e)))?
            .l()?;
        crate::saf::jstring_owned(env, s.into()).map_err(other)
    }

    impl SafTreeDocs {
        fn uri(&self, id: &str) -> String {
            document_uri(&self.tree_uri, id)
        }

        /// None when it is not there (or cannot be read).
        fn row(&self, id: &str) -> Result<Option<Row>> {
            let l: Listing = list_docs(&self.tree_uri, id, false).map_err(Error::other)?;
            Ok(l.rows.into_iter().next())
        }

        fn made(&self, id: String) -> Result<Row> {
            self.row(&id)?.ok_or_else(|| Error::new(ErrorKind::NotFound, "the new document cannot be read"))
        }
    }

    impl DocTree for SafTreeDocs {
        fn root_id(&self) -> String {
            tree_document_id(&self.tree_uri).unwrap_or_default()
        }

        fn list(&self, parent_id: &str) -> Result<Vec<Row>> {
            let l = list_docs(&self.tree_uri, parent_id, true).map_err(Error::other)?;
            // A failed query is nearly always a lost grant or a folder that went away.
            if !l.complete {
                return Err(Error::new(ErrorKind::PermissionDenied, "folder cannot be read"));
            }
            Ok(l.rows)
        }

        fn find(&self, parent_id: &str, name: &str) -> Result<Option<Row>> {
            // Local storage ids are paths: one query instead of listing the whole folder per file.
            if mtime_reliable(&self.tree_uri) {
                let sep = if parent_id.ends_with(':') { "" } else { "/" };
                return self.row(&format!("{parent_id}{sep}{name}"));
            }
            Ok(self.list(parent_id)?.into_iter().find(|r| r.name == name))
        }

        fn create(&self, parent_id: &str, mime: &str, name: &str) -> Result<Row> {
            let id = with_env(|env, ctx| {
                let (resolver, parent) = crate::saf::resolver_and_uri(env, ctx, &self.uri(parent_id)).map_err(other)?;
                let dc = env.find_class(CONTRACT)?;
                let (mime, name) = (JObject::from(env.new_string(mime)?), JObject::from(env.new_string(name)?));
                let uri = env
                    .call_static_method(
                        &dc,
                        "createDocument",
                        "(Landroid/content/ContentResolver;Landroid/net/Uri;Ljava/lang/String;Ljava/lang/String;)Landroid/net/Uri;",
                        &[JValue::Object(&resolver), JValue::Object(&parent), JValue::Object(&mime), JValue::Object(&name)],
                    )
                    .map_err(|e| IoFatal(io_err(env, "createDocument", e)))?
                    .l()?;
                if uri.is_null() {
                    return Err(other("createDocument returned null".into()));
                }
                doc_id(env, &dc, &uri)
            })?;
            self.made(id)
        }

        fn write(&self, doc_id: &str, src: &Path) -> Result<()> {
            crate::saf::write::copy_to_document(src, &self.uri(doc_id)).map(|_| ()).map_err(Error::other)
        }

        fn rename(&self, id: &str, name: &str) -> Result<Row> {
            let new_id = with_env(|env, ctx| {
                let (resolver, doc) = crate::saf::resolver_and_uri(env, ctx, &self.uri(id)).map_err(other)?;
                let dc = env.find_class(CONTRACT)?;
                let name = JObject::from(env.new_string(name)?);
                let uri = env
                    .call_static_method(
                        &dc,
                        "renameDocument",
                        "(Landroid/content/ContentResolver;Landroid/net/Uri;Ljava/lang/String;)Landroid/net/Uri;",
                        &[JValue::Object(&resolver), JValue::Object(&doc), JValue::Object(&name)],
                    )
                    .map_err(|e| IoFatal(io_err(env, "renameDocument", e)))?
                    .l()?;
                // Null: the id did not change.
                if uri.is_null() { Ok(id.to_string()) } else { doc_id(env, &dc, &uri) }
            })?;
            self.made(new_id)
        }

        fn delete(&self, id: &str) -> Result<()> {
            with_env(|env, ctx| {
                let (resolver, doc) = crate::saf::resolver_and_uri(env, ctx, &self.uri(id)).map_err(other)?;
                let dc = env.find_class(CONTRACT)?;
                let ok = env
                    .call_static_method(
                        &dc,
                        "deleteDocument",
                        "(Landroid/content/ContentResolver;Landroid/net/Uri;)Z",
                        &[JValue::Object(&resolver), JValue::Object(&doc)],
                    )
                    .map_err(|e| IoFatal(io_err(env, "deleteDocument", e)))?
                    .z()?;
                if ok { Ok(()) } else { Err(other("deleteDocument refused".into())) }
            })
        }
    }
}

#[cfg(not(target_os = "android"))]
impl DocTree for SafTreeDocs {
    fn root_id(&self) -> String {
        super::uri::tree_document_id(&self.tree_uri).unwrap_or_default()
    }
    fn list(&self, _: &str) -> Result<Vec<Row>> {
        Err(unsupported())
    }
    fn find(&self, _: &str, _: &str) -> Result<Option<Row>> {
        Err(unsupported())
    }
    fn create(&self, _: &str, _: &str, _: &str) -> Result<Row> {
        Err(unsupported())
    }
    fn write(&self, _: &str, _: &Path) -> Result<()> {
        Err(unsupported())
    }
    fn rename(&self, _: &str, _: &str) -> Result<Row> {
        Err(unsupported())
    }
    fn delete(&self, _: &str) -> Result<()> {
        Err(unsupported())
    }
}

#[cfg(not(target_os = "android"))]
fn unsupported() -> Error {
    Error::new(ErrorKind::Unsupported, "SAF trees are Android-only")
}

#[cfg(test)]
pub mod fake {
    //! Behaves like Android's local storage provider: path ids, names ignore case, " (1)" on a clash.
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    #[derive(Default)]
    pub struct FakeTree {
        /// id -> None for a folder, bytes for a file.
        pub docs: Mutex<BTreeMap<String, Option<Vec<u8>>>>,
        pub no_rename: bool,
        /// Writes stop with an error after half the bytes.
        pub disk_full: bool,
        pub lists: Mutex<usize>,
        /// Changes with every write, like a file's mtime; a rename keeps it.
        pub mtimes: Mutex<BTreeMap<String, i64>>,
    }

    impl FakeTree {
        pub fn with(files: &[(&str, &str)], dirs: &[&str]) -> Self {
            let t = Self::default();
            let mut d = t.docs.lock().unwrap();
            d.extend(dirs.iter().map(|p| (format!("primary:T/{p}"), None)));
            d.extend(files.iter().map(|(p, b)| (format!("primary:T/{p}"), Some(b.as_bytes().to_vec()))));
            drop(d);
            t
        }

        /// Every file as `path=content`.
        pub fn files(&self) -> Vec<String> {
            let d = self.docs.lock().unwrap();
            d.iter().filter_map(|(k, v)| Some(format!("{}={}", &k["primary:T/".len()..], String::from_utf8_lossy(v.as_ref()?)))).collect()
        }

        fn row(&self, id: &str) -> Option<Row> {
            let d = self.docs.lock().unwrap();
            let (k, v) = d.iter().find(|(k, _)| k.eq_ignore_ascii_case(id))?;
            let mime = if v.is_none() { MIME_DIR } else { MIME_ANY };
            let mtime = self.mtimes.lock().unwrap().get(k).copied().unwrap_or(1);
            let size = v.as_ref().map(|b| b.len() as i64);
            Some(Row { doc_id: k.clone(), name: k.rsplit('/').next()?.into(), mime: mime.into(), size, mtime, flags: 0 })
        }

        fn free_id(&self, parent: &str, name: &str) -> String {
            let taken = |n: &str| self.row(&format!("{parent}/{n}")).is_some();
            if !taken(name) {
                return format!("{parent}/{name}");
            }
            let (stem, ext) = name.rsplit_once('.').map_or((name, String::new()), |(s, e)| (s, format!(".{e}")));
            (1..).map(|i| format!("{stem} ({i}){ext}")).find(|n| !taken(n)).map(|n| format!("{parent}/{n}")).unwrap()
        }
    }

    impl DocTree for FakeTree {
        fn root_id(&self) -> String {
            "primary:T".into()
        }
        fn list(&self, parent: &str) -> Result<Vec<Row>> {
            *self.lists.lock().unwrap() += 1;
            let ids: Vec<String> = self.docs.lock().unwrap().keys().cloned().collect();
            Ok(ids.iter().filter(|k| k.rsplit_once('/').is_some_and(|(p, _)| p == parent)).filter_map(|k| self.row(k)).collect())
        }
        fn find(&self, parent: &str, name: &str) -> Result<Option<Row>> {
            Ok(self.row(&format!("{parent}/{name}")))
        }
        fn create(&self, parent: &str, mime: &str, name: &str) -> Result<Row> {
            let id = self.free_id(parent, name);
            self.docs.lock().unwrap().insert(id.clone(), (mime != MIME_DIR).then(Vec::new));
            Ok(self.row(&id).unwrap())
        }
        fn write(&self, id: &str, src: &Path) -> Result<()> {
            let bytes = std::fs::read(src)?;
            let n = if self.disk_full { bytes.len() / 2 } else { bytes.len() };
            self.docs.lock().unwrap().insert(id.into(), Some(bytes[..n].to_vec()));
            let mut m = self.mtimes.lock().unwrap();
            let next = m.values().max().unwrap_or(&1) + 1;
            m.insert(id.into(), next);
            if self.disk_full { Err(Error::other("disk full")) } else { Ok(()) }
        }
        fn rename(&self, id: &str, name: &str) -> Result<Row> {
            if self.no_rename {
                return Err(Error::other("rename not supported"));
            }
            let new = self.free_id(id.rsplit_once('/').unwrap().0, name);
            let v = self.docs.lock().unwrap().remove(id).unwrap();
            self.docs.lock().unwrap().insert(new.clone(), v);
            let mut m = self.mtimes.lock().unwrap();
            if let Some(t) = m.remove(id) {
                m.insert(new.clone(), t);
            }
            drop(m);
            Ok(self.row(&new).unwrap())
        }
        fn delete(&self, id: &str) -> Result<()> {
            self.docs.lock().unwrap().remove(id).map(|_| ()).ok_or_else(|| Error::new(ErrorKind::NotFound, "gone"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::FakeTree;
    use super::*;

    fn save_file(t: &FakeTree, parent: &str, name: &str, src: &Path) -> Result<()> {
        save_file_if(t, parent, name, src, &|_, _| Ok(()))
    }

    fn save(t: &FakeTree, name: &str, body: &str) -> Result<()> {
        let f = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(f.path(), body).unwrap();
        save_file(t, "primary:T", name, f.path())
    }

    #[test]
    fn a_new_file_gets_its_exact_name_and_leaves_no_temp() {
        let t = FakeTree::with(&[("a.txt.cosmog-part", "left by a killed run")], &[]);
        save(&t, "a.txt", "hello").unwrap();
        assert_eq!(t.files(), ["a.txt=hello"]);
    }

    #[test]
    fn replacing_works_with_and_without_rename_support() {
        for no_rename in [false, true] {
            let t = FakeTree { no_rename, ..FakeTree::with(&[("a.txt", "old")], &[]) };
            save(&t, "a.txt", "new").unwrap();
            assert_eq!(t.files(), ["a.txt=new"], "no_rename={no_rename}");
        }
    }

    #[test]
    fn a_failed_write_keeps_the_old_file_and_no_partial_one() {
        let t = FakeTree { disk_full: true, ..FakeTree::with(&[("a.txt", "old")], &[]) };
        assert!(save(&t, "a.txt", "newer").is_err());
        assert!(save(&t, "b.txt", "other").is_err());
        assert_eq!(t.files(), ["a.txt=old"]);
    }

    #[test]
    fn a_folder_with_the_name_is_not_touched() {
        let t = FakeTree::with(&[("a/x", "1")], &["a"]);
        assert!(save(&t, "a", "2").is_err());
        assert_eq!(t.files(), ["a/x=1"]);
    }
}
