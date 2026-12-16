//! Project-scoped secret references. Metadata never contains secret bytes.
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

const MAX_SECRET: usize = 8192;
const MAX_REFS: usize = 128;

pub trait SecretStore {
    fn put(&self, account: &str, secret: &[u8]) -> io::Result<()>;
    fn get(&self, account: &str) -> io::Result<Option<Vec<u8>>>;
    fn delete(&self, account: &str) -> io::Result<()>;
}

pub struct SystemStore;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Reference {
    pub name: String,
    pub stored: Option<bool>,
}

pub struct Vault<S: SecretStore> {
    store: S,
    root: PathBuf,
    metadata: PathBuf,
    scope: String,
}

pub struct Secret(Vec<u8>);
impl Secret {
    pub fn bytes(&self) -> &[u8] {
        &self.0
    }
}
impl Drop for Secret {
    fn drop(&mut self) {
        self.0.fill(0)
    }
}

pub(crate) fn valid_name(name: &str) -> bool {
    name.len() <= 64
        && name
            .bytes()
            .next()
            .is_some_and(|first| first.is_ascii_uppercase())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
}

fn scope(root: &Path) -> io::Result<String> {
    let root = root.canonicalize()?;
    if !root.is_dir() {
        return Err(io::Error::other("Project folder unavailable"));
    }
    let path = root
        .to_str()
        .ok_or_else(|| io::Error::other("Project path must be UTF-8"))?;
    let hash = path.bytes().fold(0xcbf29ce484222325u64, |hash, byte| {
        (hash ^ byte as u64).wrapping_mul(0x100000001b3)
    });
    Ok(format!("kitweft:{hash:016x}"))
}

pub fn metadata_file(root: &Path) -> io::Result<PathBuf> {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .ok_or_else(|| io::Error::other("User settings directory unavailable"))?;
    let id = scope(root)?;
    Ok(PathBuf::from(home)
        .join(".kitweft/vault")
        .join(format!("{}.json", id.trim_start_matches("kitweft:"))))
}

impl Vault<SystemStore> {
    pub fn system(root: &Path) -> io::Result<Self> {
        let metadata = metadata_file(root)?;
        Self::new(root, metadata, SystemStore)
    }
}

impl<S: SecretStore> Vault<S> {
    pub(crate) fn root(&self) -> &Path {
        &self.root
    }
    pub fn new(root: &Path, metadata: PathBuf, store: S) -> io::Result<Self> {
        Ok(Self {
            store,
            root: root.canonicalize()?,
            metadata,
            scope: scope(root)?,
        })
    }

    fn account(&self, name: &str) -> io::Result<String> {
        if !valid_name(name) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Use A-Z, 0-9 and underscore, starting with A-Z",
            ));
        }
        Ok(format!("{}:{name}", self.scope))
    }

    fn lock(&self) -> io::Result<fs::File> {
        let parent = self
            .metadata
            .parent()
            .ok_or_else(|| io::Error::other("Vault directory unavailable"))?;
        fs::create_dir_all(parent)?;
        let file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.metadata.with_extension("lock"))?;
        crate::settings_lock(file)
    }

    fn names(&self) -> io::Result<BTreeSet<String>> {
        self.parse_names(&self.metadata_value()?)
    }
    fn metadata_value(&self) -> io::Result<Value> {
        let info = match self.metadata.symlink_metadata() {
            Ok(info) => info,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(json!({"names":[]}));
            }
            Err(error) => return Err(error),
        };
        if !info.is_file() || info.len() > 32 * 1024 {
            return Err(io::Error::other("Invalid vault reference file"));
        }
        Ok(serde_json::from_reader(
            fs::File::open(&self.metadata)?.take(32769),
        )?)
    }
    fn parse_names(&self, data: &Value) -> io::Result<BTreeSet<String>> {
        let names = data["names"]
            .as_array()
            .ok_or_else(|| io::Error::other("Invalid vault references"))?;
        let mut result = BTreeSet::new();
        for name in names {
            let name = name
                .as_str()
                .ok_or_else(|| io::Error::other("Invalid vault reference"))?;
            self.account(name)?;
            result.insert(name.to_owned());
        }
        Ok(result)
    }

    pub fn bindings(&self) -> io::Result<BTreeMap<String, BTreeSet<String>>> {
        let data = self.metadata_value()?;
        let registered = self.parse_names(&data)?;
        let mut bindings = BTreeMap::new();
        if let Some(entries) = data["bindings"].as_object() {
            for (profile, names) in entries {
                if profile.len() > 120 || profile.chars().any(char::is_control) {
                    return Err(io::Error::other("Unknown saved service profile"));
                }
                let names = names
                    .as_array()
                    .ok_or_else(|| io::Error::other("Invalid service bindings"))?;
                let mut selected = BTreeSet::new();
                for name in names {
                    let name = name
                        .as_str()
                        .ok_or_else(|| io::Error::other("Invalid service binding"))?;
                    self.account(name)?;
                    if !registered.contains(name) {
                        return Err(io::Error::other("Service binding has no reference"));
                    }
                    selected.insert(name.to_owned());
                }
                bindings.insert(profile.clone(), selected);
            }
        }
        Ok(bindings)
    }

    fn write_names(
        &self,
        names: &BTreeSet<String>,
        bindings: &BTreeMap<String, BTreeSet<String>>,
    ) -> io::Result<()> {
        let parent = self
            .metadata
            .parent()
            .ok_or_else(|| io::Error::other("Vault directory unavailable"))?;
        fs::create_dir_all(parent)?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos();
        let temp = self
            .metadata
            .with_extension(format!("{}-{stamp}.tmp", std::process::id()));
        let output = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temp)?;
        let result = (|| {
            serde_json::to_writer(&output, &json!({"names":names,"bindings":bindings}))?;
            output.sync_all()?;
            fs::rename(&temp, &self.metadata)
        })();
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result
    }

    pub fn register(&self, name: &str) -> io::Result<()> {
        self.account(name)?;
        let _guard = self.lock()?;
        let mut names = self.names()?;
        let bindings = self.bindings()?;
        if names.len() >= MAX_REFS && !names.contains(name) {
            return Err(io::Error::other("Vault has reached its reference limit"));
        }
        names.insert(name.to_owned());
        self.write_names(&names, &bindings)
    }

    pub fn bind(&self, profile: &str, name: &str) -> io::Result<()> {
        self.account(name)?;
        let _guard = self.lock()?;
        if !crate::session::profiles(&self.root).contains(&profile) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Select a detected service profile",
            ));
        }
        let names = self.names()?;
        if !names.contains(name) {
            return Err(io::ErrorKind::NotFound.into());
        }
        let mut bindings = self.bindings()?;
        bindings
            .entry(profile.to_owned())
            .or_default()
            .insert(name.to_owned());
        self.write_names(&names, &bindings)
    }

    pub fn unbind(&self, profile: &str, name: &str) -> io::Result<()> {
        self.account(name)?;
        let _guard = self.lock()?;
        let names = self.names()?;
        let mut bindings = self.bindings()?;
        if let Some(selected) = bindings.get_mut(profile) {
            selected.remove(name);
        }
        self.write_names(&names, &bindings)
    }

    /// Only resolve the dedicated reference after transfer confirmation.
    pub(crate) fn webdav_token(&self) -> io::Result<Secret> {
        let name = "KITWEFT_WEBDAV_TOKEN";
        if !self.names()?.contains(name) {
            return Err(io::Error::other(
                "Register KITWEFT_WEBDAV_TOKEN in Secrets first",
            ));
        }
        self.store
            .get(&self.account(name)?)?
            .map(Secret)
            .ok_or_else(|| io::Error::other("WebDAV token unavailable"))
    }

    /// Resolve only after the user confirms a specific launch. Returned bytes zero on drop.
    pub fn profile_secrets(&self, profile: &str) -> io::Result<Vec<(String, Secret)>> {
        crate::policy::check(&self.root, crate::policy::Action::Secret)?;
        if !crate::session::profiles(&self.root).contains(&profile) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Select a detected service profile",
            ));
        }
        let mut bindings = self.bindings()?;
        let names = bindings.remove(profile).unwrap_or_default();
        let mut resolved = Vec::new();
        for name in names {
            let bytes = self
                .store
                .get(&self.account(&name)?)?
                .ok_or_else(|| io::Error::other(format!("Secret {name} is missing")))?;
            resolved.push((name, Secret(bytes)));
        }
        Ok(resolved)
    }

    pub fn references(&self) -> io::Result<Vec<Reference>> {
        self.names()?
            .into_iter()
            .map(|name| {
                let mut secret = self.store.get(&self.account(&name)?);
                let stored = secret.as_ref().ok().map(Option::is_some);
                if let Ok(Some(bytes)) = secret.as_mut() {
                    bytes.fill(0)
                }
                Ok(Reference { name, stored })
            })
            .collect()
    }

    pub fn store_from_reader(&self, name: &str, reader: &mut impl Read) -> io::Result<()> {
        let account = self.account(name)?;
        let mut secret = Secret(Vec::new());
        reader
            .take((MAX_SECRET + 1) as u64)
            .read_to_end(&mut secret.0)?;
        if secret.0.is_empty() || secret.0.len() > MAX_SECRET {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Secret must be 1 to 8192 bytes",
            ));
        }
        let _guard = self.lock()?;
        if !self.names()?.contains(name) {
            return Err(io::Error::other("Register this reference first"));
        }
        self.store.put(&account, secret.bytes())
    }

    pub fn remove(&self, name: &str) -> io::Result<()> {
        let account = self.account(name)?;
        let _guard = self.lock()?;
        let mut names = self.names()?;
        let mut bindings = self.bindings()?;
        if !names.contains(name) {
            return Err(io::ErrorKind::NotFound.into());
        }
        self.store.delete(&account)?;
        names.remove(name);
        for selected in bindings.values_mut() {
            selected.remove(name);
        }
        self.write_names(&names, &bindings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct Memory(Mutex<std::collections::BTreeMap<String, Vec<u8>>>);
    impl SecretStore for Memory {
        fn put(&self, key: &str, value: &[u8]) -> io::Result<()> {
            self.0.lock().unwrap().insert(key.into(), value.into());
            Ok(())
        }
        fn get(&self, key: &str) -> io::Result<Option<Vec<u8>>> {
            Ok(self.0.lock().unwrap().get(key).cloned())
        }
        fn delete(&self, key: &str) -> io::Result<()> {
            self.0.lock().unwrap().remove(key);
            Ok(())
        }
    }

    #[test]
    fn unavailable_store_does_not_hide_registered_names() {
        struct Denied;
        impl SecretStore for Denied {
            fn get(&self, _: &str) -> io::Result<Option<Vec<u8>>> {
                Err(io::ErrorKind::PermissionDenied.into())
            }
            fn put(&self, _: &str, _: &[u8]) -> io::Result<()> {
                unreachable!()
            }
            fn delete(&self, _: &str) -> io::Result<()> {
                unreachable!()
            }
        }
        let root = std::env::temp_dir().join(format!("kitweft-denied-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let v = Vault::new(&root, root.join("refs.json"), Denied).unwrap();
        v.register("TEST_KEY").unwrap();
        let items = v.references().unwrap();
        assert_eq!(items[0].name, "TEST_KEY");
        assert_eq!(items[0].stored, None);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn lock_waits_for_transient_contention_and_never_overwrites_an_active_writer() {
        let root = std::env::temp_dir().join(format!("kw-contention-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let file = root.join("refs.json");
        let vault =
            Vault::new(&root, file.clone(), Memory(Mutex::new(Default::default()))).unwrap();
        let guard = vault.lock().unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(40));
            drop(guard)
        });
        vault.register("FIRST").unwrap();
        release.join().unwrap();
        let guard = vault.lock().unwrap();
        let before = fs::read(&file).unwrap();
        assert_eq!(
            vault.register("SECOND").unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        assert_eq!(fs::read(&file).unwrap(), before);
        drop(guard);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn metadata_contains_refs_only_and_secret_input_is_bounded() {
        let root = std::env::temp_dir().join(format!("kitweft-vault-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        fs::write(
            root.join("Cargo.toml"),
            "[package]\nname = \"vault-test\"\n",
        )
        .unwrap();
        let metadata = root.join("metadata.json");
        let vault = Vault::new(
            &root,
            metadata.clone(),
            Memory(Mutex::new(Default::default())),
        )
        .unwrap();
        vault.register("DATABASE_URL").unwrap();
        assert!(vault.bind("unrecognized profile", "DATABASE_URL").is_err());
        vault.bind("cargo run", "DATABASE_URL").unwrap();
        assert!(vault.profile_secrets("cargo run").is_err());
        assert_eq!(
            vault.references().unwrap(),
            [Reference {
                name: "DATABASE_URL".into(),
                stored: Some(false)
            }]
        );
        vault
            .store_from_reader("DATABASE_URL", &mut &b"private-value"[..])
            .unwrap();
        let secrets = vault.profile_secrets("cargo run").unwrap();
        assert_eq!(secrets.len(), 1);
        assert_eq!(secrets[0].0, "DATABASE_URL");
        assert_eq!(secrets[0].1.bytes(), b"private-value");
        drop(secrets);
        assert_eq!(
            vault.references().unwrap(),
            [Reference {
                name: "DATABASE_URL".into(),
                stored: Some(true)
            }]
        );
        assert!(
            !fs::read_to_string(&metadata)
                .unwrap()
                .contains("private-value")
        );
        assert!(
            vault
                .store_from_reader("UNREGISTERED", &mut &b"x"[..])
                .is_err()
        );
        assert!(
            vault
                .store_from_reader("DATABASE_URL", &mut &vec![b'x'; MAX_SECRET + 1][..])
                .is_err()
        );
        assert!(vault.register("INVALID-NAME").is_err());
        vault.unbind("cargo run", "DATABASE_URL").unwrap();
        assert!(vault.bindings().unwrap()["cargo run"].is_empty());
        vault.bind("cargo run", "DATABASE_URL").unwrap();
        vault.remove("DATABASE_URL").unwrap();
        assert!(vault.references().unwrap().is_empty());
        assert!(vault.webdav_token().is_err());
        vault.register("KITWEFT_WEBDAV_TOKEN").unwrap();
        assert!(vault.webdav_token().is_err());
        vault
            .store_from_reader("KITWEFT_WEBDAV_TOKEN", &mut &b"fixture-only"[..])
            .unwrap();
        assert_eq!(vault.webdav_token().unwrap().bytes(), b"fixture-only");
        assert!(
            !fs::read_to_string(&metadata)
                .unwrap()
                .contains("fixture-only")
        );
        assert!(vault.bindings().unwrap()["cargo run"].is_empty());
        fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::{SecretStore, SystemStore};
    use std::{
        ffi::{CString, c_void},
        io, ptr,
    };
    type CF = *const c_void;
    const UTF8: u32 = 0x0800_0100;
    const NOT_FOUND: i32 = -25300;
    const DUPLICATE: i32 = -25299;
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithCString(allocator: CF, text: *const i8, encoding: u32) -> CF;
        fn CFDataCreate(allocator: CF, bytes: *const u8, count: isize) -> CF;
        fn CFDataGetBytePtr(data: CF) -> *const u8;
        fn CFDataGetLength(data: CF) -> isize;
        fn CFDataGetTypeID() -> usize;
        fn CFGetTypeID(value: CF) -> usize;
        fn CFDictionaryCreate(
            allocator: CF,
            keys: *const CF,
            values: *const CF,
            count: isize,
            key_callbacks: CF,
            value_callbacks: CF,
        ) -> CF;
        fn CFRelease(value: CF);
        static kCFBooleanTrue: CF;
    }
    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        fn SecItemAdd(attributes: CF, result: *mut CF) -> i32;
        fn SecItemCopyMatching(query: CF, result: *mut CF) -> i32;
        fn SecItemUpdate(query: CF, attributes: CF) -> i32;
        fn SecItemDelete(query: CF) -> i32;
        static kSecClass: CF;
        static kSecClassGenericPassword: CF;
        static kSecAttrService: CF;
        static kSecAttrAccount: CF;
        static kSecValueData: CF;
        static kSecReturnData: CF;
        static kSecMatchLimit: CF;
        static kSecMatchLimitOne: CF;
    }
    struct Owned(CF);
    impl Drop for Owned {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CFRelease(self.0) }
            }
        }
    }
    fn owned(value: CF) -> io::Result<Owned> {
        if value.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(Owned(value))
        }
    }
    fn string(value: &str) -> io::Result<Owned> {
        let bytes = CString::new(value).map_err(|_| io::ErrorKind::InvalidInput)?;
        owned(unsafe { CFStringCreateWithCString(ptr::null(), bytes.as_ptr(), UTF8) })
    }
    fn dictionary(keys: &[CF], values: &[CF]) -> io::Result<Owned> {
        owned(unsafe {
            CFDictionaryCreate(
                ptr::null(),
                keys.as_ptr(),
                values.as_ptr(),
                keys.len() as isize,
                ptr::null(),
                ptr::null(),
            )
        })
    }
    fn error(status: i32) -> io::Error {
        io::Error::other(format!("Keychain operation failed ({status})"))
    }
    impl SecretStore for SystemStore {
        fn put(&self, account: &str, secret: &[u8]) -> io::Result<()> {
            let service = string("dev.kitweft.vault")?;
            let account = string(account)?;
            let data = owned(unsafe {
                CFDataCreate(ptr::null(), secret.as_ptr(), secret.len() as isize)
            })?;
            let keys = unsafe { [kSecClass, kSecAttrService, kSecAttrAccount, kSecValueData] };
            let values = unsafe { [kSecClassGenericPassword, service.0, account.0, data.0] };
            let add = dictionary(&keys, &values)?;
            let status = unsafe { SecItemAdd(add.0, ptr::null_mut()) };
            if status == 0 {
                return Ok(());
            }
            if status != DUPLICATE {
                return Err(error(status));
            }
            let query = dictionary(&keys[..3], &values[..3])?;
            let update = dictionary(&keys[3..], &values[3..])?;
            let status = unsafe { SecItemUpdate(query.0, update.0) };
            if status == 0 {
                Ok(())
            } else {
                Err(error(status))
            }
        }
        fn get(&self, account: &str) -> io::Result<Option<Vec<u8>>> {
            let service = string("dev.kitweft.vault")?;
            let account = string(account)?;
            let keys = unsafe {
                [
                    kSecClass,
                    kSecAttrService,
                    kSecAttrAccount,
                    kSecReturnData,
                    kSecMatchLimit,
                ]
            };
            let values = unsafe {
                [
                    kSecClassGenericPassword,
                    service.0,
                    account.0,
                    kCFBooleanTrue,
                    kSecMatchLimitOne,
                ]
            };
            let query = dictionary(&keys, &values)?;
            let mut raw = ptr::null();
            let status = unsafe { SecItemCopyMatching(query.0, &mut raw) };
            if status == NOT_FOUND {
                return Ok(None);
            }
            if status != 0 {
                return Err(error(status));
            }
            let data = owned(raw)?;
            if unsafe { CFGetTypeID(data.0) } != unsafe { CFDataGetTypeID() } {
                return Err(io::Error::other("Keychain returned unexpected data"));
            }
            let length = unsafe { CFDataGetLength(data.0) };
            if !(0..=8192).contains(&length) {
                return Err(io::Error::other("Keychain value exceeds limit"));
            }
            let ptr = unsafe { CFDataGetBytePtr(data.0) };
            if ptr.is_null() && length > 0 {
                return Err(io::Error::other("Keychain data unavailable"));
            }
            Ok(Some(if length == 0 {
                Vec::new()
            } else {
                unsafe { std::slice::from_raw_parts(ptr, length as usize) }.to_vec()
            }))
        }
        fn delete(&self, account: &str) -> io::Result<()> {
            let service = string("dev.kitweft.vault")?;
            let account = string(account)?;
            let keys = unsafe { [kSecClass, kSecAttrService, kSecAttrAccount] };
            let values = unsafe { [kSecClassGenericPassword, service.0, account.0] };
            let query = dictionary(&keys, &values)?;
            let status = unsafe { SecItemDelete(query.0) };
            if status == 0 || status == NOT_FOUND {
                Ok(())
            } else {
                Err(error(status))
            }
        }
    }
}

#[cfg(windows)]
mod windows {
    use super::{MAX_SECRET, SecretStore, SystemStore};
    use std::{ffi::c_void, io, os::windows::ffi::OsStrExt, ptr};
    #[repr(C)]
    struct FileTime {
        low: u32,
        high: u32,
    }
    #[repr(C)]
    struct Credential {
        flags: u32,
        kind: u32,
        target: *mut u16,
        comment: *mut u16,
        written: FileTime,
        blob_size: u32,
        blob: *mut u8,
        persist: u32,
        attribute_count: u32,
        attributes: *mut c_void,
        alias: *mut u16,
        username: *mut u16,
    }
    #[link(name = "Advapi32")]
    unsafe extern "system" {
        fn CredWriteW(value: *const Credential, flags: u32) -> i32;
        fn CredReadW(target: *const u16, kind: u32, flags: u32, out: *mut *mut Credential) -> i32;
        fn CredDeleteW(target: *const u16, kind: u32, flags: u32) -> i32;
        fn CredFree(value: *mut c_void);
    }
    #[link(name = "Kernel32")]
    unsafe extern "system" {
        fn GetLastError() -> u32;
    }
    fn name(value: &str) -> Vec<u16> {
        std::ffi::OsStr::new(value)
            .encode_wide()
            .chain([0])
            .collect()
    }
    fn failure() -> io::Error {
        io::Error::from_raw_os_error(unsafe { GetLastError() } as i32)
    }
    impl SecretStore for SystemStore {
        fn put(&self, account: &str, secret: &[u8]) -> io::Result<()> {
            if secret.len() > 2560 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Windows credentials are limited to 2560 bytes",
                ));
            }
            let mut target = name(account);
            let mut value = secret.to_vec();
            let item = Credential {
                flags: 0,
                kind: 1,
                target: target.as_mut_ptr(),
                comment: ptr::null_mut(),
                written: FileTime { low: 0, high: 0 },
                blob_size: value.len() as u32,
                blob: value.as_mut_ptr(),
                persist: 2,
                attribute_count: 0,
                attributes: ptr::null_mut(),
                alias: ptr::null_mut(),
                username: ptr::null_mut(),
            };
            let result = unsafe { CredWriteW(&item, 0) };
            value.fill(0);
            if result == 0 { Err(failure()) } else { Ok(()) }
        }
        fn get(&self, account: &str) -> io::Result<Option<Vec<u8>>> {
            let target = name(account);
            let mut raw = ptr::null_mut();
            if unsafe { CredReadW(target.as_ptr(), 1, 0, &mut raw) } == 0 {
                let error = failure();
                return if error.raw_os_error() == Some(1168) {
                    Ok(None)
                } else {
                    Err(error)
                };
            }
            if raw.is_null() {
                return Err(io::Error::other("Credential Manager returned no item"));
            }
            let item = unsafe { &*raw };
            let value = if item.blob_size as usize > MAX_SECRET
                || (item.blob.is_null() && item.blob_size > 0)
            {
                Err(io::Error::other("Credential Manager returned invalid data"))
            } else {
                Ok(if item.blob_size == 0 {
                    Vec::new()
                } else {
                    unsafe { std::slice::from_raw_parts(item.blob, item.blob_size as usize) }
                        .to_vec()
                })
            };
            unsafe { CredFree(raw.cast()) };
            value.map(Some)
        }
        fn delete(&self, account: &str) -> io::Result<()> {
            let target = name(account);
            if unsafe { CredDeleteW(target.as_ptr(), 1, 0) } != 0 {
                return Ok(());
            }
            let error = failure();
            if error.raw_os_error() == Some(1168) {
                Ok(())
            } else {
                Err(error)
            }
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{MAX_SECRET, SecretStore, SystemStore};
    use std::{
        io::{self, Read, Write},
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    fn tool() -> io::Result<&'static str> {
        [
            "/usr/bin/secret-tool",
            "/bin/secret-tool",
            "/usr/local/bin/secret-tool",
        ]
        .into_iter()
        .find(|path| std::path::Path::new(path).is_file())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "secret-tool is unavailable"))
    }
    fn call(
        verb: &str,
        account: &str,
        secret: Option<&[u8]>,
    ) -> io::Result<(i32, Vec<u8>, Vec<u8>)> {
        let mut command = Command::new(tool()?);
        command.arg(verb);
        if verb == "store" {
            command.arg("--label=Kitweft");
        }
        command
            .args(["kitweft-account", account])
            .stdin(if secret.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn()?;
        if let Some(bytes) = secret {
            child
                .stdin
                .take()
                .ok_or_else(|| io::Error::other("Secret Service input unavailable"))?
                .write_all(bytes)?;
        }
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let output = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            stdout
                .take((MAX_SECRET + 1) as u64)
                .read_to_end(&mut bytes)
                .map(|_| bytes)
        });
        let errors = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            stderr.take(1025).read_to_end(&mut bytes).map(|_| bytes)
        });
        let until = Instant::now() + Duration::from_secs(8);
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if Instant::now() >= until {
                let _ = child.kill();
                let _ = child.wait();
                return Err(io::ErrorKind::TimedOut.into());
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        while (!output.is_finished() || !errors.is_finished()) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        if !output.is_finished() || !errors.is_finished() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok((
            status.code().unwrap_or(-1),
            output
                .join()
                .map_err(|_| io::Error::other("Secret Service output failed"))??,
            errors
                .join()
                .map_err(|_| io::Error::other("Secret Service failed"))??,
        ))
    }
    impl SecretStore for SystemStore {
        fn put(&self, account: &str, secret: &[u8]) -> io::Result<()> {
            let (code, _, _) = call("store", account, Some(secret))?;
            if code == 0 {
                Ok(())
            } else {
                Err(io::Error::other("Secret Service could not store the value"))
            }
        }
        fn get(&self, account: &str) -> io::Result<Option<Vec<u8>>> {
            let (code, value, errors) = call("lookup", account, None)?;
            if code == 0 {
                return Ok(Some(value));
            }
            if code == 1 && errors.is_empty() {
                Ok(None)
            } else {
                Err(io::Error::other("Secret Service lookup failed"))
            }
        }
        fn delete(&self, account: &str) -> io::Result<()> {
            let (code, _, _) = call("clear", account, None)?;
            if code == 0 {
                Ok(())
            } else {
                Err(io::Error::other("Secret Service removal failed"))
            }
        }
    }
}

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
impl SecretStore for SystemStore {
    fn put(&self, _: &str, _: &[u8]) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    fn get(&self, _: &str) -> io::Result<Option<Vec<u8>>> {
        Err(io::ErrorKind::Unsupported.into())
    }
    fn delete(&self, _: &str) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}
