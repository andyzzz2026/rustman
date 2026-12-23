//! Git-friendly YAML workspace storage for collections and environments.
//!
//! Layout:
//! ```text
//! <workspace_root>/
//! ├── collections/
//! │   └── <collection_slug>/
//! │       ├── collection.yaml
//! │       ├── <request_slug>.yaml
//! │       └── <folder_slug>/
//! │           ├── folder.yaml
//! │           └── <nested_request_slug>.yaml
//! ├── environments/
//! │   └── <env_slug>.yaml
//! └── rustman.db
//! ```

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use core_model::{Collection, CollectionFolder, CollectionItem, Environment, RequestSpec};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::StorageError;

const COLLECTIONS_DIR: &str = "collections";
const ENVIRONMENTS_DIR: &str = "environments";
const COLLECTION_FILE: &str = "collection.yaml";
const FOLDER_FILE: &str = "folder.yaml";
const DB_FILE: &str = "rustman.db";

#[derive(Debug, Serialize, Deserialize)]
struct CollectionMeta {
    id: Uuid,
    name: String,
    #[serde(default)]
    description: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct FolderMeta {
    id: Uuid,
    name: String,
    #[serde(default)]
    description: String,
}

/// Manages local-first YAML collections and environments inside a workspace directory.
#[derive(Debug, Clone)]
pub struct WorkspaceStore {
    root: PathBuf,
}

impl WorkspaceStore {
    /// Opens (or initializes) a workspace directory, creating `collections/` and `environments/`.
    pub fn open(root: impl Into<PathBuf>) -> Result<Self, StorageError> {
        let root = root.into();
        let store = Self { root };
        ensure_dir(&store.collections_dir())?;
        ensure_dir(&store.environments_dir())?;
        Ok(store)
    }

    /// Returns the root path of this workspace.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Returns the `collections/` directory path.
    pub fn collections_dir(&self) -> PathBuf {
        self.root.join(COLLECTIONS_DIR)
    }

    /// Returns the `environments/` directory path.
    pub fn environments_dir(&self) -> PathBuf {
        self.root.join(ENVIRONMENTS_DIR)
    }

    /// Returns the default SQLite database path inside this workspace.
    pub fn db_path(&self) -> PathBuf {
        self.root.join(DB_FILE)
    }

    // -----------------------------------------------------------------------
    // Environments CRUD
    // -----------------------------------------------------------------------

    /// Lists all environments stored in `environments/*.yaml`, sorted by name.
    pub fn list_environments(&self) -> Result<Vec<Environment>, StorageError> {
        let dir = self.environments_dir();
        if !dir.exists() {
            return Ok(Vec::new());
        }

        let mut envs: Vec<Environment> = Vec::new();
        for entry in read_dir(&dir)? {
            let entry = entry.map_err(|source| io_err(&dir, source))?;
            let path = entry.path();
            if path.is_file() && is_yaml(&path) {
                envs.push(read_yaml(&path)?);
            }
        }
        envs.sort_by_key(|a| a.name.to_lowercase());
        Ok(envs)
    }

    /// Loads an environment by its name.
    pub fn load_environment(&self, name: &str) -> Result<Environment, StorageError> {
        let path = self.environment_path(name)?;
        if path.exists() {
            return read_yaml(&path);
        }
        // Fallback: scan YAML files in case the display name differs from filename.
        self.list_environments()?
            .into_iter()
            .find(|e| e.name == name)
            .ok_or_else(|| StorageError::NotFound(format!("environment '{name}'")))
    }

    /// Saves an environment atomically to `environments/<slug>.yaml`.
    pub fn save_environment(&self, env: &Environment) -> Result<PathBuf, StorageError> {
        let dir = self.environments_dir();
        ensure_dir(&dir)?;
        let path = self.environment_path(&env.name)?;
        write_yaml_atomic(&path, env)?;
        Ok(path)
    }

    /// Renames an environment on disk by writing the updated file atomically and removing the
    /// previous slug file if its path changed.
    pub fn rename_environment(
        &self,
        old_name: &str,
        updated: &Environment,
    ) -> Result<PathBuf, StorageError> {
        let new_path = self.save_environment(updated)?;
        if let Ok(old_path) = self.environment_path(old_name)
            && old_path != new_path
            && old_path.exists()
        {
            fs::remove_file(&old_path).map_err(|source| io_err(&old_path, source))?;
        }
        Ok(new_path)
    }

    /// Deletes an environment by name.
    pub fn delete_environment(&self, name: &str) -> Result<(), StorageError> {
        let path = self.environment_path(name)?;
        if path.exists() {
            fs::remove_file(&path).map_err(|source| io_err(&path, source))?;
            return Ok(());
        }
        Err(StorageError::NotFound(format!("environment '{name}'")))
    }

    fn environment_path(&self, name: &str) -> Result<PathBuf, StorageError> {
        let slug = sanitize_name(name)?;
        Ok(self.environments_dir().join(format!("{slug}.yaml")))
    }

    // -----------------------------------------------------------------------
    // Collections CRUD
    // -----------------------------------------------------------------------

    /// Lists all collections in `collections/`, recursively loading nested folders and requests.
    pub fn list_collections(&self) -> Result<Vec<Collection>, StorageError> {
        let dir = self.collections_dir();
        if !dir.exists() {
            return Ok(Vec::new());
        }

        let mut collections = Vec::new();
        for entry in read_dir(&dir)? {
            let entry = entry.map_err(|source| io_err(&dir, source))?;
            let path = entry.path();
            if path.is_dir() && path.join(COLLECTION_FILE).exists() {
                collections.push(load_collection_dir(&path)?);
            }
        }
        collections.sort_by_key(|a| a.name.to_lowercase());
        Ok(collections)
    }

    /// Loads a collection by name.
    pub fn load_collection(&self, name: &str) -> Result<Collection, StorageError> {
        let dir = self.collection_dir(name)?;
        if dir.join(COLLECTION_FILE).exists() {
            return load_collection_dir(&dir);
        }
        self.list_collections()?
            .into_iter()
            .find(|c| c.name == name)
            .ok_or_else(|| StorageError::NotFound(format!("collection '{name}'")))
    }

    /// Saves a full collection tree to `collections/<slug>/`, replacing stale YAML files inside
    /// that collection directory while writing every file atomically.
    pub fn save_collection(&self, collection: &Collection) -> Result<PathBuf, StorageError> {
        let dir = self.collection_dir(&collection.name)?;
        // Rebuild directory cleanly so deleted/renamed items don't linger as orphans.
        if dir.exists() {
            fs::remove_dir_all(&dir).map_err(|source| io_err(&dir, source))?;
        }
        ensure_dir(&dir)?;

        let meta = CollectionMeta {
            id: collection.id,
            name: collection.name.clone(),
            description: collection.description.clone(),
        };
        write_yaml_atomic(&dir.join(COLLECTION_FILE), &meta)?;
        write_items_recursive(&dir, &collection.items)?;
        Ok(dir)
    }

    /// Renames a collection on disk by saving the updated directory and removing the old slug
    /// directory if its path changed.
    pub fn rename_collection(
        &self,
        old_name: &str,
        updated: &Collection,
    ) -> Result<PathBuf, StorageError> {
        let new_dir = self.save_collection(updated)?;
        if let Ok(old_dir) = self.collection_dir(old_name)
            && old_dir != new_dir
            && old_dir.exists()
        {
            fs::remove_dir_all(&old_dir).map_err(|source| io_err(&old_dir, source))?;
        }
        Ok(new_dir)
    }

    /// Deletes a collection directory and all of its nested folders/requests.
    pub fn delete_collection(&self, name: &str) -> Result<(), StorageError> {
        let dir = self.collection_dir(name)?;
        if dir.exists() {
            fs::remove_dir_all(&dir).map_err(|source| io_err(&dir, source))?;
            return Ok(());
        }
        Err(StorageError::NotFound(format!("collection '{name}'")))
    }

    /// Saves (creates or updates) a single request inside a collection/folder path.
    pub fn save_request(
        &self,
        collection_name: &str,
        folder_path: &[&str],
        spec: &RequestSpec,
    ) -> Result<PathBuf, StorageError> {
        let mut dir = self.collection_dir(collection_name)?;
        if !dir.join(COLLECTION_FILE).exists() {
            return Err(StorageError::NotFound(format!(
                "collection '{collection_name}'"
            )));
        }
        for folder in folder_path {
            let slug = sanitize_name(folder)?;
            dir = dir.join(slug);
            ensure_dir(&dir)?;
            let folder_meta_path = dir.join(FOLDER_FILE);
            if !folder_meta_path.exists() {
                let meta = FolderMeta {
                    id: Uuid::new_v4(),
                    name: (*folder).to_owned(),
                    description: String::new(),
                };
                write_yaml_atomic(&folder_meta_path, &meta)?;
            }
        }

        // If a file with the same request ID already exists in this folder, overwrite it.
        if let Some(existing) = find_request_file_by_id(&dir, spec.id)? {
            write_yaml_atomic(&existing, spec)?;
            return Ok(existing);
        }

        let base_slug = sanitize_name(if spec.name.trim().is_empty() {
            spec.method.as_str()
        } else {
            &spec.name
        })?;
        let candidate = dir.join(format!("{base_slug}.yaml"));
        let path = if candidate.exists() {
            let short_id = &spec.id.simple().to_string()[..8];
            dir.join(format!("{base_slug}-{short_id}.yaml"))
        } else {
            candidate
        };

        write_yaml_atomic(&path, spec)?;
        Ok(path)
    }

    /// Deletes a single request by ID inside a collection/folder path.
    pub fn delete_request(
        &self,
        collection_name: &str,
        folder_path: &[&str],
        request_id: Uuid,
    ) -> Result<(), StorageError> {
        let mut dir = self.collection_dir(collection_name)?;
        for folder in folder_path {
            let slug = sanitize_name(folder)?;
            dir = dir.join(slug);
        }
        if !dir.exists() {
            return Err(StorageError::NotFound(format!(
                "folder path in collection '{collection_name}'"
            )));
        }
        if let Some(path) = find_request_file_by_id(&dir, request_id)? {
            fs::remove_file(&path).map_err(|source| io_err(&path, source))?;
            return Ok(());
        }
        Err(StorageError::NotFound(format!(
            "request '{request_id}' in collection '{collection_name}'"
        )))
    }

    fn collection_dir(&self, name: &str) -> Result<PathBuf, StorageError> {
        let slug = sanitize_name(name)?;
        Ok(self.collections_dir().join(slug))
    }
}

/// Atomically writes `bytes` to `path` by writing to a sibling temp file, flushing, and renaming.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), StorageError> {
    if let Some(parent) = path.parent() {
        ensure_dir(parent)?;
    }

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("rustman");
    let tmp_name = format!(".{file_name}.{}.tmp", Uuid::new_v4().simple());
    let tmp_path = path
        .parent()
        .map(|p| p.join(&tmp_name))
        .unwrap_or_else(|| PathBuf::from(&tmp_name));

    let write_res = (|| -> std::io::Result<()> {
        let mut file = File::create(&tmp_path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(source) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(io_err(&tmp_path, source));
    }

    if let Err(source) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(io_err(path, source));
    }

    Ok(())
}

/// Sanitizes a display name into a filesystem-safe slug for Windows/macOS/Linux.
pub fn sanitize_name(name: &str) -> Result<String, StorageError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(StorageError::InvalidName("name cannot be empty".into()));
    }

    let mut out = String::with_capacity(trimmed.len());
    let mut prev_dash = false;
    for ch in trimmed.chars() {
        let invalid = matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
            || ch.is_control()
            || ch.is_whitespace();
        if invalid {
            if !prev_dash && !out.is_empty() {
                out.push('-');
                prev_dash = true;
            }
        } else {
            out.push(ch.to_ascii_lowercase());
            prev_dash = ch == '-';
        }
    }

    let cleaned = out.trim_matches(|c| c == '-' || c == '.' || c == ' ');
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        return Err(StorageError::InvalidName(format!(
            "'{name}' produces an empty filename"
        )));
    }

    let upper = cleaned.to_ascii_uppercase();
    let is_reserved = matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );

    if is_reserved {
        Ok(format!("{cleaned}_"))
    } else {
        Ok(cleaned.to_owned())
    }
}

fn write_items_recursive(dir: &Path, items: &[CollectionItem]) -> Result<(), StorageError> {
    let mut used_names = HashSet::new();

    for item in items {
        match item {
            CollectionItem::Folder(folder) => {
                let slug = unique_slug(&folder.name, folder.id, &mut used_names)?;
                let folder_dir = dir.join(slug);
                ensure_dir(&folder_dir)?;
                let meta = FolderMeta {
                    id: folder.id,
                    name: folder.name.clone(),
                    description: folder.description.clone(),
                };
                write_yaml_atomic(&folder_dir.join(FOLDER_FILE), &meta)?;
                write_items_recursive(&folder_dir, &folder.items)?;
            }
            CollectionItem::Request(spec) => {
                let fallback = if spec.name.trim().is_empty() {
                    spec.method.as_str()
                } else {
                    &spec.name
                };
                let slug = unique_slug(fallback, spec.id, &mut used_names)?;
                let path = dir.join(format!("{slug}.yaml"));
                write_yaml_atomic(&path, spec.as_ref())?;
            }
        }
    }

    Ok(())
}

fn unique_slug(name: &str, id: Uuid, used: &mut HashSet<String>) -> Result<String, StorageError> {
    let base = sanitize_name(name).unwrap_or_else(|_| "item".to_owned());
    let candidate = if used.contains(&base) {
        let short_id = &id.simple().to_string()[..8];
        format!("{base}-{short_id}")
    } else {
        base
    };
    used.insert(candidate.clone());
    Ok(candidate)
}

fn load_collection_dir(dir: &Path) -> Result<Collection, StorageError> {
    let meta: CollectionMeta = read_yaml(&dir.join(COLLECTION_FILE))?;
    let items = load_items_recursive(dir, true)?;
    Ok(Collection {
        id: meta.id,
        name: meta.name,
        description: meta.description,
        items,
    })
}

fn load_items_recursive(dir: &Path, is_root: bool) -> Result<Vec<CollectionItem>, StorageError> {
    let mut folders = Vec::new();
    let mut requests = Vec::new();

    for entry in read_dir(dir)? {
        let entry = entry.map_err(|source| io_err(dir, source))?;
        let path = entry.path();
        if path.is_dir() {
            let meta_path = path.join(FOLDER_FILE);
            let meta = if meta_path.exists() {
                read_yaml::<FolderMeta>(&meta_path)?
            } else {
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("folder")
                    .to_owned();
                FolderMeta {
                    id: Uuid::new_v4(),
                    name,
                    description: String::new(),
                }
            };
            let items = load_items_recursive(&path, false)?;
            folders.push(CollectionFolder {
                id: meta.id,
                name: meta.name,
                description: meta.description,
                items,
            });
        } else if path.is_file() && is_yaml(&path) {
            let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if (is_root && file_name == COLLECTION_FILE) || (!is_root && file_name == FOLDER_FILE) {
                continue;
            }
            let spec: RequestSpec = read_yaml(&path)?;
            requests.push(spec);
        }
    }

    folders.sort_by_key(|a| a.name.to_lowercase());
    requests.sort_by_key(|a| a.name.to_lowercase());

    let mut items = Vec::with_capacity(folders.len() + requests.len());
    items.extend(folders.into_iter().map(CollectionItem::Folder));
    items.extend(
        requests
            .into_iter()
            .map(|r| CollectionItem::Request(Box::new(r))),
    );
    Ok(items)
}

fn find_request_file_by_id(dir: &Path, request_id: Uuid) -> Result<Option<PathBuf>, StorageError> {
    for entry in read_dir(dir)? {
        let entry = entry.map_err(|source| io_err(dir, source))?;
        let path = entry.path();
        if !path.is_file() || !is_yaml(&path) {
            continue;
        }
        let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if file_name == COLLECTION_FILE || file_name == FOLDER_FILE {
            continue;
        }
        if let Ok(spec) = read_yaml::<RequestSpec>(&path)
            && spec.id == request_id
        {
            return Ok(Some(path));
        }
    }
    Ok(None)
}

fn write_yaml_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), StorageError> {
    let yaml = serde_yaml_ng::to_string(value).map_err(|source| StorageError::Yaml {
        path: path.to_path_buf(),
        source,
    })?;
    atomic_write(path, yaml.as_bytes())
}

fn read_yaml<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T, StorageError> {
    let content = fs::read_to_string(path).map_err(|source| io_err(path, source))?;
    serde_yaml_ng::from_str(&content).map_err(|source| StorageError::Yaml {
        path: path.to_path_buf(),
        source,
    })
}

fn ensure_dir(path: &Path) -> Result<(), StorageError> {
    if !path.exists() {
        fs::create_dir_all(path).map_err(|source| io_err(path, source))?;
    }
    Ok(())
}

fn read_dir(path: &Path) -> Result<fs::ReadDir, StorageError> {
    fs::read_dir(path).map_err(|source| io_err(path, source))
}

fn is_yaml(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("yaml") | Some("yml")
    )
}

fn io_err(path: &Path, source: std::io::Error) -> StorageError {
    StorageError::Io {
        path: path.to_path_buf(),
        source,
    }
}
