use crate::elf::ElfParser;
use crate::types::{A2lEntry, A2lEntryStore, Endianness};
use anyhow::{bail, Context, Result};
use rusqlite::{params, Connection, OpenFlags};
use std::fs::OpenOptions;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, SystemTime};

/// 数据包文件的引用，只记录路径，自身不持有数据库连接。
///
/// 每个操作都在方法内部临时打开连接、用完即关，因此操作之间不占用
/// `.a2ldata` 文件：Windows 上长期持有连接会使文件无法被删除或覆盖，
/// 导致构建系统清理输出目录时失败。
pub struct DataPackage {
    path: PathBuf,
    lock_path: Option<PathBuf>,
}

#[derive(Clone)]
pub struct PackageMeta {
    pub file_name: String,
    pub elf_path: Option<String>,
    pub entry_count: usize,
    pub created_at: i64,
    pub parser_version: String,
    pub elf_mtime: i64,
    /// ELF 的字节序，生成数据包时从 ELF 文件头读出来记下。
    /// 没记这一项的是加它之前生成的数据包，按不兼容处理（见 `probe_stale`）；
    /// 经 `open` / `open_path` 打开的数据包一定有值
    pub byte_order: Option<Endianness>,
}

/// 过期数据包探测结果：携带重新生成缓存所需的恢复信息
pub struct StaleProbe {
    /// 数据包内记录的解析器版本；旧 schema 无版本列时为 None
    pub parser_version: Option<String>,
    /// meta 表中记录的原始 ELF 路径；读不到时为 None（由调用方推断）
    pub elf_path: Option<String>,
    /// ELF 当前 mtime 与包内记录不一致（仅 elf_hint 提供时可能为 true）
    pub elf_mtime_mismatch: bool,
    /// 版本号对得上，但 meta 里没记 ELF 字节序：加这一项之前生成的数据包
    pub missing_byte_order: bool,
}

impl StaleProbe {
    /// 过期后重新生成数据包该用的 ELF；文件还在不在由调用方判断。
    ///
    /// 调用方刚打开的 ELF（`elf_hint`）优先。按 ELF 打开时，数据包是"ELF 旁边的那个
    /// 文件"，用户要的就是这个 ELF；包里记的是生成时的位置，ELF 和数据包一起拷贝或
    /// 移动到别的目录以后，按它去生成解决不了用户打开的这个 ELF 的过期。
    /// 直接打开数据包时没有 `elf_hint`，用包里记录的路径；旧包没记路径时，从包文件名
    /// 去掉 `.a2ldata` 后缀推断。
    pub fn recover_elf(&self, package_path: &Path, elf_hint: Option<&Path>) -> Option<String> {
        elf_hint
            .map(|p| p.to_string_lossy().to_string())
            .or_else(|| self.elf_path.clone())
            .or_else(|| {
                package_path
                    .to_string_lossy()
                    .strip_suffix(".a2ldata")
                    .map(str::to_string)
            })
    }
}

fn elf_mtime(elf_path: &Path) -> Result<i64> {
    let mtime = std::fs::metadata(elf_path)?
        .modified()
        .context("无法读取 ELF 修改时间")?;
    Ok(mtime
        .duration_since(SystemTime::UNIX_EPOCH)
        .context("ELF 修改时间早于 Unix 纪元")?
        .as_secs() as i64)
}

impl DataPackage {
    const PARSER_VERSION: &str = env!("CARGO_PKG_VERSION");

    pub fn get_package_path(elf_path: &Path) -> PathBuf {
        elf_path.with_extension("elf.a2ldata")
    }

    pub fn exists(elf_path: &Path) -> bool {
        let package_path = Self::get_package_path(elf_path);
        package_path.exists()
    }

    pub fn parser_version() -> &'static str {
        Self::PARSER_VERSION
    }

    /// 只读探测数据包是否为"过期缓存"（版本不符 / ELF 已修改 / 旧 schema / 没记字节序）。
    ///
    /// 与 `open_path` 不同：以只读方式打开，不建表、不创建文件，
    /// 因此对垃圾文件或陌生 SQLite 库无副作用。非过期情况返回 None。
    pub fn probe_stale(package_path: &Path, elf_hint: Option<&Path>) -> Option<StaleProbe> {
        let db = Connection::open_with_flags(package_path, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;

        // meta 表不存在（非数据包文件或空数据库）则不属于"过期"问题
        let has_meta: bool = db
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'meta'",
                [],
                |_| Ok(true),
            )
            .unwrap_or(false);
        if !has_meta {
            return None;
        }

        // 新 schema：读取完整 meta 行
        let full_row: Option<(Option<String>, String, Option<i64>)> = db
            .query_row(
                "SELECT elf_path, parser_version, elf_mtime FROM meta WHERE id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .ok();

        if let Some((elf_path, parser_version, recorded_mtime)) = full_row {
            if parser_version != Self::PARSER_VERSION {
                return Some(StaleProbe {
                    parser_version: Some(parser_version),
                    elf_path,
                    elf_mtime_mismatch: false,
                    missing_byte_order: false,
                });
            }
            // 版本一致，且包内记录了 mtime 时，检查 ELF 是否已修改
            if let (Some(elf), Some(recorded)) = (elf_hint, recorded_mtime) {
                if let Ok(current) = elf_mtime(elf) {
                    if current != recorded {
                        return Some(StaleProbe {
                            parser_version: Some(parser_version),
                            elf_path,
                            elf_mtime_mismatch: true,
                            missing_byte_order: false,
                        });
                    }
                }
            }
            // 版本号对得上也可能不兼容：没记 ELF 字节序的同样是旧版本生成的数据包
            if Self::query_byte_order(&db).is_none() {
                return Some(StaleProbe {
                    parser_version: Some(parser_version),
                    elf_path,
                    elf_mtime_mismatch: false,
                    missing_byte_order: true,
                });
            }
            return None;
        }

        // meta 表存在但完整行读取失败：旧 schema 数据包，同样视为过期
        let elf_path: Option<String> = db
            .query_row("SELECT elf_path FROM meta WHERE id = 1", [], |row| row.get(0))
            .ok()
            .flatten();
        Some(StaleProbe {
            parser_version: None,
            elf_path,
            elf_mtime_mismatch: false,
            missing_byte_order: false,
        })
    }

    pub fn open(elf_path: &Path) -> Result<Self> {
        let package_path = Self::get_package_path(elf_path);

        let meta = Self::with_read_only(&package_path, |db| {
            Self::validate_parser_version(db)?;
            Self::query_meta(db)
        })?;
        // 校验 ELF 修改时间与数据包记录是否一致
        if elf_mtime(elf_path)? != meta.elf_mtime {
            bail!("ELF 已修改，与数据包不匹配，请重新生成缓存");
        }

        Ok(Self {
            path: package_path,
            lock_path: None,
        })
    }

    /// 打开已有数据包：只读校验解析器版本，不建表、不创建文件。
    pub fn open_path(path: &Path) -> Result<Self> {
        Self::with_read_only(path, Self::validate_parser_version)?;

        Ok(Self {
            path: path.to_path_buf(),
            lock_path: None,
        })
    }

    pub fn create(elf_path: &Path) -> Result<Self> {
        let package_path = Self::get_package_path(elf_path);
        let lock_path = Self::acquire_create_lock(&package_path)?;
        let file_name = elf_path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "unknown".to_string());

        if package_path.exists() {
            std::fs::remove_file(&package_path).context("无法替换旧数据包")?;
        }
        let db = Connection::open(&package_path).context("无法创建数据包")?;

        db.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS meta (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                file_name TEXT,
                elf_path TEXT,
                entry_count INTEGER DEFAULT 0,
                created_at INTEGER,
                parser_version TEXT NOT NULL,
                elf_mtime INTEGER,
                byte_order TEXT
            );
            
            CREATE TABLE IF NOT EXISTS a2l_entries (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                full_name TEXT NOT NULL,
                address INTEGER NOT NULL,
                size INTEGER NOT NULL,
                a2l_type TEXT NOT NULL,
                type_name TEXT NOT NULL,
                bit_offset INTEGER,
                bit_size INTEGER,
                array_index TEXT,
                symbol_link_name TEXT,
                symbol_link_offset INTEGER
            );
            
            CREATE INDEX IF NOT EXISTS idx_a2l_entries_name ON a2l_entries(full_name);
            "#,
        )
        .context("无法初始化数据包")?;

        let created_at = chrono::Utc::now().timestamp();
        db.execute(
            "INSERT OR REPLACE INTO meta (id, file_name, elf_path, created_at, parser_version, elf_mtime, byte_order) VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                file_name,
                elf_path.to_string_lossy().to_string(),
                created_at,
                Self::PARSER_VERSION,
                elf_mtime(elf_path)?,
                Self::elf_byte_order(elf_path),
            ],
        )?;

        Ok(Self {
            path: package_path,
            lock_path: Some(lock_path),
        })
    }

    pub fn create_at(path: &Path, elf_path: &Path) -> Result<Self> {
        let lock_path = Self::acquire_create_lock(path)?;
        let file_name = elf_path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "unknown".to_string());

        if path.exists() {
            std::fs::remove_file(path).context("无法替换旧数据包")?;
        }
        let db = Connection::open(path).context("无法创建数据包")?;

        db.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS meta (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                file_name TEXT,
                elf_path TEXT,
                entry_count INTEGER DEFAULT 0,
                created_at INTEGER,
                parser_version TEXT NOT NULL,
                elf_mtime INTEGER,
                byte_order TEXT
            );
            
            CREATE TABLE IF NOT EXISTS a2l_entries (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                full_name TEXT NOT NULL,
                address INTEGER NOT NULL,
                size INTEGER NOT NULL,
                a2l_type TEXT NOT NULL,
                type_name TEXT NOT NULL,
                bit_offset INTEGER,
                bit_size INTEGER,
                array_index TEXT,
                symbol_link_name TEXT,
                symbol_link_offset INTEGER
            );
            
            CREATE INDEX IF NOT EXISTS idx_a2l_entries_name ON a2l_entries(full_name);
            "#,
        )
        .context("无法初始化数据包")?;

        let created_at = chrono::Utc::now().timestamp();
        db.execute(
            "INSERT OR REPLACE INTO meta (id, file_name, elf_path, created_at, parser_version, elf_mtime, byte_order) VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                file_name,
                elf_path.to_string_lossy().to_string(),
                created_at,
                Self::PARSER_VERSION,
                elf_mtime(elf_path)?,
                Self::elf_byte_order(elf_path),
            ],
        )?;

        Ok(Self {
            path: path.to_path_buf(),
            lock_path: Some(lock_path),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn lock_path_for(path: &Path) -> PathBuf {
        path.with_extension("a2ldata.lock")
    }

    fn acquire_create_lock(path: &Path) -> Result<PathBuf> {
        let lock_path = Self::lock_path_for(path);
        let timeout = Duration::from_secs(120);
        let start = SystemTime::now();

        loop {
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&lock_path)
            {
                Ok(file) => {
                    drop(file);
                    return Ok(lock_path);
                }
                Err(err) if err.kind() == ErrorKind::AlreadyExists => {
                    if start.elapsed().unwrap_or_default() > timeout {
                        bail!("等待数据包生成锁超时: {}", lock_path.display());
                    }
                    thread::sleep(Duration::from_millis(200));
                }
                Err(err) => {
                    return Err(err)
                        .with_context(|| format!("无法创建数据包生成锁: {}", lock_path.display()));
                }
            }
        }
    }

    fn release_create_lock(&mut self) {
        if let Some(lock_path) = self.lock_path.take() {
            let _ = std::fs::remove_file(lock_path);
        }
    }

    /// 以只读方式临时打开数据库执行 `f`，返回前关闭连接（不建表、不写文件）
    fn with_read_only<T>(path: &Path, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .context("无法打开数据包")?;
        f(&db)
    }

    fn validate_parser_version(db: &Connection) -> Result<()> {
        // meta 表不存在（非数据包文件或空数据库）时不是"版本过旧"
        let has_meta: bool = db
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'meta'",
                [],
                |_| Ok(true),
            )
            .unwrap_or(false);
        if !has_meta {
            bail!("不是有效的数据包文件");
        }

        let version: String = db
            .query_row("SELECT parser_version FROM meta WHERE id = 1", [], |row| {
                row.get(0)
            })
            .context("数据包版本过旧，请重新生成")?;

        if version != Self::PARSER_VERSION {
            bail!(
                "数据包由解析器版本 {} 生成，当前版本为 {}，请重新生成",
                version,
                Self::PARSER_VERSION
            );
        }

        // 没记 ELF 字节序的是加这一项之前生成的数据包，按不兼容处理
        if Self::query_byte_order(db).is_none() {
            bail!("数据包没有记录 ELF 的字节序，请重新生成");
        }

        Ok(())
    }

    pub fn get_meta(&self) -> Result<PackageMeta> {
        Self::with_read_only(&self.path, Self::query_meta)
    }

    fn query_meta(db: &Connection) -> Result<PackageMeta> {
        let mut meta = db
            .query_row(
                "SELECT file_name, elf_path, entry_count, created_at, parser_version, elf_mtime FROM meta WHERE id = 1",
                [],
                |row| {
                    Ok(PackageMeta {
                        file_name: row.get(0)?,
                        elf_path: row.get(1)?,
                        entry_count: row.get::<_, i64>(2)? as usize,
                        created_at: row.get(3)?,
                        parser_version: row.get(4)?,
                        elf_mtime: row.get(5)?,
                        byte_order: None,
                    })
                },
            )
            .context("无法读取数据包元信息")?;

        meta.byte_order = Self::query_byte_order(db);

        Ok(meta)
    }

    /// meta 表里记的 ELF 字节序，存的是 A2L 的 BYTE_ORDER 写法。
    /// 这一列是后来加的：升级前生成的数据包没有，读不到按 None
    fn query_byte_order(db: &Connection) -> Option<Endianness> {
        db.query_row(
            "SELECT byte_order FROM meta WHERE id = 1",
            [],
            |row| row.get::<_, Option<String>>(0),
        )
        .ok()
        .flatten()
        .and_then(|keyword| Endianness::from_byte_order_keyword(&keyword))
    }

    /// 生成数据包时从 ELF 文件头读字节序；读不出来记 NULL
    fn elf_byte_order(elf_path: &Path) -> Option<&'static str> {
        ElfParser::read_endianness(elf_path).map(|e| e.byte_order_keyword())
    }

    pub fn save_entries(&mut self, store: &A2lEntryStore) -> Result<()> {
        let entry_count = store.len();

        let mut db = Connection::open(&self.path).context("无法打开数据包")?;
        let tx = db.transaction().context("无法开始事务")?;

        tx.execute("DELETE FROM a2l_entries", [])
            .context("无法清除旧条目")?;

        {
            let mut stmt = tx
                .prepare(
                    "INSERT INTO a2l_entries 
                     (full_name, address, size, a2l_type, type_name, bit_offset, bit_size, array_index, symbol_link_name, symbol_link_offset)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                )
                .context("无法准备插入语句")?;

            for entry in &store.entries {
                let array_index_str = entry
                    .array_index
                    .as_ref()
                    .filter(|v| !v.is_empty())
                    .map(|v| serde_json::to_string(v).unwrap_or_default());

                stmt.execute(params![
                    entry.full_name,
                    entry.address,
                    entry.size,
                    entry.a2l_type,
                    entry.type_name,
                    entry.bit_offset,
                    entry.bit_size,
                    array_index_str,
                    entry.symbol_link_name,
                    entry.symbol_link_offset,
                ])
                .context("无法插入条目")?;
            }
        }

        tx.execute(
            "UPDATE meta SET entry_count = ?1 WHERE id = 1",
            params![entry_count as i64],
        )?;

        tx.commit().context("无法提交事务")?;
        // 先关闭连接再释放生成锁，否则 Windows 上等待锁的进程无法替换数据包文件
        drop(db);
        self.release_create_lock();

        Ok(())
    }

    /// 用同一次只读连接读出元信息与全部条目，读完即关
    pub fn load_all(&self) -> Result<(PackageMeta, A2lEntryStore)> {
        Self::with_read_only(&self.path, |db| {
            let meta = Self::query_meta(db)?;
            let entries = Self::query_entries(db)?;
            Ok((meta, entries))
        })
    }

    pub fn load_entries(&self) -> Result<A2lEntryStore> {
        Self::with_read_only(&self.path, Self::query_entries)
    }

    fn query_entries(db: &Connection) -> Result<A2lEntryStore> {
        let mut stmt = db.prepare(
            "SELECT full_name, address, size, a2l_type, type_name, bit_offset, bit_size, array_index, symbol_link_name, symbol_link_offset 
             FROM a2l_entries ORDER BY full_name"
        ).context("无法准备查询")?;

        let entries = stmt
            .query_map([], |row| {
                let full_name: String = row.get(0)?;
                let address: u64 = row.get(1)?;
                let size: usize = row.get(2)?;
                let a2l_type: String = row.get(3)?;
                let type_name: String = row.get(4)?;
                let bit_offset: Option<usize> = row.get(5)?;
                let bit_size: Option<usize> = row.get(6)?;
                let array_index_str: Option<String> = row.get(7)?;
                let symbol_link_name: Option<String> = row.get(8)?;
                let symbol_link_offset: Option<u64> = row.get(9)?;

                let array_index =
                    array_index_str.and_then(|s| serde_json::from_str::<Vec<usize>>(&s).ok());

                let mut entry = A2lEntry::new(full_name, address, size, a2l_type, type_name);
                if let (Some(bo), Some(bs)) = (bit_offset, bit_size) {
                    entry = entry.with_bitfield(bo, bs);
                }
                if let Some(idx) = array_index {
                    if !idx.is_empty() {
                        entry = entry.with_array_index(idx);
                    }
                }
                if let (Some(name), Some(offset)) = (symbol_link_name, symbol_link_offset) {
                    entry = entry.with_symbol_link(name, offset);
                }

                Ok(entry)
            })
            .context("无法查询条目")?
            .collect::<Result<Vec<_>, _>>()
            .context("无法解析条目")?;

        let mut store = A2lEntryStore::new();
        for entry in entries {
            store.add(entry);
        }

        Ok(store)
    }

    pub fn entry_count(&self) -> Result<usize> {
        let count = self.get_meta().map(|meta| meta.entry_count).unwrap_or(0);

        Ok(count)
    }
}

impl Drop for DataPackage {
    fn drop(&mut self) {
        self.release_create_lock();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use std::fs;

    fn temp_path(name: &str) -> PathBuf {
        let unique = format!(
            "a2l-editor-{}-{}-{}",
            name,
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        );
        std::env::temp_dir().join(unique)
    }

    /// 只带文件头的 ELF 内容：EI_DATA 为 1 是小端，2 是大端
    fn elf_ident(ei_data: u8) -> Vec<u8> {
        let mut header = vec![0u8; 20];
        header[..4].copy_from_slice(&[0x7F, b'E', b'L', b'F']);
        header[4] = 2;
        header[5] = ei_data;
        header
    }

    /// 带小端文件头的临时 ELF：数据包会从文件头读出字节序记下来
    fn temp_elf(name: &str) -> PathBuf {
        let elf_path = temp_path(name).with_extension("elf");
        fs::write(&elf_path, elf_ident(1)).unwrap();
        elf_path
    }

    #[test]
    fn new_package_records_parser_version() {
        let elf_path = temp_elf("package-version");
        let db_path = elf_path.with_extension("elf.a2ldata");

        let package = DataPackage::create_at(&db_path, &elf_path).unwrap();        let meta = package.get_meta().unwrap();

        assert_eq!(meta.parser_version, env!("CARGO_PKG_VERSION"));
        drop(package);
        let reopened = DataPackage::open_path(&db_path).unwrap();
        assert_eq!(
            reopened.get_meta().unwrap().parser_version,
            env!("CARGO_PKG_VERSION")
        );
        let _ = fs::remove_file(db_path);
    }

    #[test]
    fn create_at_replaces_old_schema_package() {
        let elf_path = temp_elf("replace-old-package");
        let db_path = elf_path.with_extension("elf.a2ldata");
        let db = Connection::open(&db_path).unwrap();
        db.execute_batch(
            r#"
            CREATE TABLE meta (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                file_name TEXT,
                elf_path TEXT,
                entry_count INTEGER DEFAULT 0,
                created_at INTEGER
            );
            INSERT INTO meta (id, file_name, elf_path, entry_count, created_at)
            VALUES (1, "old.elf", "old.elf", 0, 0);
            "#,
        )
        .unwrap();
        drop(db);

        let package = DataPackage::create_at(&db_path, &elf_path).unwrap();
        assert_eq!(
            package.get_meta().unwrap().parser_version,
            env!("CARGO_PKG_VERSION")
        );
        drop(package);
        let _ = fs::remove_file(db_path);
    }

    #[test]
    fn create_lock_is_removed_after_save() {
        let elf_path = temp_elf("locked-package");
        let db_path = elf_path.with_extension("elf.a2ldata");
        let lock_path = DataPackage::lock_path_for(&db_path);

        let mut package = DataPackage::create_at(&db_path, &elf_path).unwrap();
        assert!(lock_path.exists());

        package.save_entries(&A2lEntryStore::new()).unwrap();
        assert!(!lock_path.exists());

        drop(package);
        let _ = fs::remove_file(db_path);
    }

    #[test]
    fn open_rejects_modified_elf() {
        let dir = temp_path("mtime-check");
        fs::create_dir_all(&dir).unwrap();
        let elf_path = dir.join("sample.elf");
        fs::write(&elf_path, elf_ident(1)).unwrap();
        let db_path = dir.join("sample.elf.a2ldata");

        let mut package = DataPackage::create(&elf_path).unwrap();
        let _ = package.save_entries(&A2lEntryStore::new()).unwrap();
        drop(package);

        // ELF 未修改时可正常打开
        assert!(DataPackage::open(&elf_path).is_ok());

        // 模拟 ELF 重新编译：修改内容并更新时间戳
        let new_mtime = SystemTime::now() + Duration::from_secs(10);
        let mut rebuilt = elf_ident(1);
        rebuilt.extend_from_slice(b"new");
        fs::write(&elf_path, rebuilt).unwrap();
        let f = fs::File::options().write(true).open(&elf_path).unwrap();
        f.set_modified(new_mtime).unwrap();
        drop(f);

        let err = match DataPackage::open(&elf_path) {
            Ok(_) => panic!("ELF 修改后不应打开数据包"),
            Err(err) => err.to_string(),
        };
        assert!(err.contains("请重新生成缓存"));

        let _ = fs::remove_file(&db_path);
        let _ = fs::remove_file(&elf_path);
    }

    #[test]
    fn old_package_without_parser_version_is_rejected() {
        let db_path = temp_path("old-package.a2ldata");
        let db = Connection::open(&db_path).unwrap();
        db.execute_batch(
            r#"
            CREATE TABLE meta (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                file_name TEXT,
                elf_path TEXT,
                entry_count INTEGER DEFAULT 0,
                created_at INTEGER
            );
            INSERT INTO meta (id, file_name, elf_path, entry_count, created_at)
            VALUES (1, "sample.elf", "sample.elf", 0, 0);
            "#,
        )
        .unwrap();
        drop(db);

        let err = match DataPackage::open_path(&db_path) {
            Ok(_) => panic!("旧数据包不应被打开"),
            Err(err) => err.to_string(),
        };
        assert!(err.contains("数据包版本过旧"));
        let _ = fs::remove_file(db_path);
    }

    #[test]
    fn probe_stale_detects_version_mismatch() {
        let elf_path = temp_elf("probe-version");
        let db_path = elf_path.with_extension("elf.a2ldata");

        let package = DataPackage::create_at(&db_path, &elf_path).unwrap();
        drop(package);
        // 篡改为旧版本号，模拟升级后打开旧缓存
        let db = Connection::open(&db_path).unwrap();
        db.execute("UPDATE meta SET parser_version = '0.0.1' WHERE id = 1", [])
            .unwrap();
        drop(db);

        let probe = DataPackage::probe_stale(&db_path, Some(&elf_path)).unwrap();
        assert_eq!(probe.parser_version.as_deref(), Some("0.0.1"));
        assert!(!probe.elf_mtime_mismatch);
        assert!(!probe.missing_byte_order);
        assert_eq!(
            probe.elf_path.as_deref(),
            Some(elf_path.to_string_lossy().as_ref())
        );

        let _ = fs::remove_file(db_path);
        let _ = fs::remove_file(elf_path);
    }

    #[test]
    fn probe_stale_returns_none_for_fresh_package() {
        let elf_path = temp_elf("probe-fresh");
        let db_path = elf_path.with_extension("elf.a2ldata");

        let package = DataPackage::create_at(&db_path, &elf_path).unwrap();
        drop(package);

        assert!(DataPackage::probe_stale(&db_path, Some(&elf_path)).is_none());

        let _ = fs::remove_file(db_path);
        let _ = fs::remove_file(elf_path);
    }

    #[test]
    fn probe_stale_detects_mtime_mismatch() {
        let elf_path = temp_elf("probe-mtime");
        let db_path = elf_path.with_extension("elf.a2ldata");

        let package = DataPackage::create_at(&db_path, &elf_path).unwrap();
        drop(package);
        // 篡改记录的 mtime，模拟 ELF 重新编译
        let db = Connection::open(&db_path).unwrap();
        db.execute(
            "UPDATE meta SET elf_mtime = elf_mtime - 10 WHERE id = 1",
            [],
        )
        .unwrap();
        drop(db);

        let probe = DataPackage::probe_stale(&db_path, Some(&elf_path)).unwrap();
        assert!(probe.elf_mtime_mismatch);
        assert_eq!(probe.parser_version.as_deref(), Some(env!("CARGO_PKG_VERSION")));

        let _ = fs::remove_file(db_path);
        let _ = fs::remove_file(elf_path);
    }

    #[test]
    fn probe_stale_ignores_foreign_files() {
        // 垃圾字节文件：不是过期问题
        let garbage = temp_path("probe-garbage.a2ldata");
        fs::write(&garbage, b"not a sqlite file").unwrap();
        assert!(DataPackage::probe_stale(&garbage, None).is_none());
        let _ = fs::remove_file(garbage);

        // 不存在的路径：不创建新文件
        let missing = temp_path("probe-missing.a2ldata");
        assert!(DataPackage::probe_stale(&missing, None).is_none());
        assert!(!missing.exists());
    }

    #[test]
    fn probe_stale_detects_old_schema_package() {
        let db_path = temp_path("probe-old-schema.a2ldata");
        let db = Connection::open(&db_path).unwrap();
        db.execute_batch(
            r#"
            CREATE TABLE meta (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                file_name TEXT,
                elf_path TEXT,
                entry_count INTEGER DEFAULT 0,
                created_at INTEGER
            );
            INSERT INTO meta (id, file_name, elf_path, entry_count, created_at)
            VALUES (1, "sample.elf", "sample.elf", 0, 0);
            "#,
        )
        .unwrap();
        drop(db);

        let probe = DataPackage::probe_stale(&db_path, None).unwrap();
        assert!(probe.parser_version.is_none());
        assert_eq!(probe.elf_path.as_deref(), Some("sample.elf"));

        let _ = fs::remove_file(db_path);
    }

    /// 直接构造一个过期探测结果，只用得上它记的 ELF 路径
    fn probe_recording(elf_path: Option<&Path>) -> StaleProbe {
        StaleProbe {
            parser_version: None,
            elf_path: elf_path.map(|p| p.to_string_lossy().to_string()),
            elf_mtime_mismatch: false,
            missing_byte_order: false,
        }
    }

    #[test]
    fn recover_elf_prefers_the_elf_the_caller_opened() {
        // ELF 和数据包一起拷到了新目录，包里记的还是老位置（那份还在）：
        // 用户打开的是新目录的 ELF，就按它重新生成
        let old = temp_elf("recover-old");
        let opened = temp_elf("recover-opened");
        let package = opened.with_extension("elf.a2ldata");
        let probe = probe_recording(Some(&old));

        let got = probe.recover_elf(&package, Some(&opened)).unwrap();
        assert_eq!(got, opened.to_string_lossy());

        // 用户打开的 ELF 已经不在了：照样返回它，由调用方报 elf_exists = false，
        // 不换成包里记的那个
        let gone = temp_path("recover-gone").with_extension("elf");
        let got = probe.recover_elf(&package, Some(&gone)).unwrap();
        assert_eq!(got, gone.to_string_lossy());

        let _ = fs::remove_file(old);
        let _ = fs::remove_file(opened);
    }

    #[test]
    fn recover_elf_without_opened_elf_uses_recorded_path() {
        // 直接打开数据包：用的是包里记录的 ELF，路径还在不在都不变
        let recorded = temp_elf("recover-recorded");
        let package = temp_path("recover-package").with_extension("a2ldata");
        let probe = probe_recording(Some(&recorded));
        let got = probe.recover_elf(&package, None).unwrap();
        assert_eq!(got, recorded.to_string_lossy());

        let dead = temp_path("recover-dead").with_extension("elf");
        let probe = probe_recording(Some(&dead));
        let got = probe.recover_elf(&package, None).unwrap();
        assert_eq!(got, dead.to_string_lossy());

        // 旧包没记 ELF 路径：从包文件名去掉 .a2ldata 后缀推断
        let probe = probe_recording(None);
        let got = probe.recover_elf(&package, None).unwrap();
        let inferred = package
            .to_string_lossy()
            .strip_suffix(".a2ldata")
            .unwrap()
            .to_string();
        assert_eq!(got, inferred);

        let _ = fs::remove_file(recorded);
    }

    #[test]
    fn open_path_ignores_foreign_files() {
        // 垃圾字节文件：不是数据包，也不应被误报为"版本过旧"
        let garbage = temp_path("open-garbage.a2ldata");
        fs::write(&garbage, b"not a sqlite file").unwrap();
        let err = match DataPackage::open_path(&garbage) {
            Ok(_) => panic!("垃圾文件不应被打开"),
            Err(err) => err.to_string(),
        };
        assert!(err.contains("不是有效的数据包文件"));
        let _ = fs::remove_file(garbage);

        // 不存在的路径：只读打开，不创建新文件
        let missing = temp_path("open-missing.a2ldata");
        assert!(DataPackage::open_path(&missing).is_err());
        assert!(!missing.exists());
    }

    /// 写一个只有文件头的 ELF：EI_DATA 为 1 是小端，2 是大端
    fn write_elf_ident(name: &str, ei_data: u8) -> PathBuf {
        let elf_path = temp_path(name).with_extension("elf");
        fs::write(&elf_path, elf_ident(ei_data)).unwrap();
        elf_path
    }

    #[test]
    fn package_records_elf_byte_order() {
        let elf_path = write_elf_ident("byte-order-big", 2);
        let db_path = elf_path.with_extension("elf.a2ldata");

        let package = DataPackage::create_at(&db_path, &elf_path).unwrap();
        assert_eq!(package.get_meta().unwrap().byte_order, Some(Endianness::Big));
        drop(package);

        let reopened = DataPackage::open_path(&db_path).unwrap();
        assert_eq!(reopened.get_meta().unwrap().byte_order, Some(Endianness::Big));
        drop(reopened);

        let little = write_elf_ident("byte-order-little", 1);
        let little_db = little.with_extension("elf.a2ldata");
        let package = DataPackage::create_at(&little_db, &little).unwrap();
        assert_eq!(
            package.get_meta().unwrap().byte_order,
            Some(Endianness::Little)
        );
        drop(package);

        let _ = fs::remove_file(db_path);
        let _ = fs::remove_file(elf_path);
        let _ = fs::remove_file(little_db);
        let _ = fs::remove_file(little);
    }

    #[test]
    fn package_without_byte_order_is_stale_even_on_same_version() {
        // 加 byte_order 列之前生成的数据包：版本号对得上也不兼容，引导重新生成
        let db_path = temp_path("no-byte-order.a2ldata");
        let db = Connection::open(&db_path).unwrap();
        db.execute_batch(&format!(
            r#"
            CREATE TABLE meta (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                file_name TEXT,
                elf_path TEXT,
                entry_count INTEGER DEFAULT 0,
                created_at INTEGER,
                parser_version TEXT NOT NULL,
                elf_mtime INTEGER
            );
            INSERT INTO meta (id, file_name, elf_path, entry_count, created_at, parser_version, elf_mtime)
            VALUES (1, "sample.elf", "sample.elf", 0, 0, "{}", 0);
            "#,
            env!("CARGO_PKG_VERSION")
        ))
        .unwrap();
        drop(db);

        let probe = DataPackage::probe_stale(&db_path, None).unwrap();
        assert!(probe.missing_byte_order);
        assert!(!probe.elf_mtime_mismatch);
        assert_eq!(
            probe.parser_version.as_deref(),
            Some(env!("CARGO_PKG_VERSION"))
        );
        assert_eq!(probe.elf_path.as_deref(), Some("sample.elf"));

        let err = match DataPackage::open_path(&db_path) {
            Ok(_) => panic!("没记字节序的数据包不应被打开"),
            Err(err) => err.to_string(),
        };
        assert!(err.contains("字节序"), "{err}");

        let _ = fs::remove_file(db_path);
    }

    #[test]
    fn package_with_null_byte_order_is_stale() {
        // 有这一列但没记上值（生成时读不出 ELF 文件头）：同样按不兼容处理
        let not_elf = temp_path("not-elf").with_extension("elf");
        fs::write(&not_elf, b"not an elf file").unwrap();
        let db_path = temp_path("null-byte-order.a2ldata");

        let package = DataPackage::create_at(&db_path, &not_elf).unwrap();
        assert_eq!(package.get_meta().unwrap().byte_order, None);
        drop(package);

        let probe = DataPackage::probe_stale(&db_path, Some(&not_elf)).unwrap();
        assert!(probe.missing_byte_order);
        assert!(!probe.elf_mtime_mismatch);
        assert!(DataPackage::open_path(&db_path).is_err());

        let _ = fs::remove_file(db_path);
        let _ = fs::remove_file(not_elf);
    }

    /// 通过 /proc/self/fd 检查当前进程是否仍持有某文件的句柄
    #[cfg(target_os = "linux")]
    fn is_file_open(path: &Path) -> bool {
        let target = fs::canonicalize(path).unwrap();
        fs::read_dir("/proc/self/fd")
            .map(|fds| {
                fds.filter_map(|fd| fd.ok())
                    .filter_map(|fd| fs::read_link(fd.path()).ok())
                    .any(|link| link == target)
            })
            .unwrap_or(false)
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn operations_release_package_file_handle() {
        let elf_path = temp_elf("no-open-handle");
        let db_path = elf_path.with_extension("elf.a2ldata");

        // 生成路径：写入并提交后不应残留句柄
        let mut package = DataPackage::create_at(&db_path, &elf_path).unwrap();
        package.save_entries(&A2lEntryStore::new()).unwrap();
        assert!(!is_file_open(&db_path));
        drop(package);

        // 自检：持有句柄时必须能检测到
        let probe = fs::File::open(&db_path).unwrap();
        assert!(is_file_open(&db_path));
        drop(probe);

        // 读取路径：各方法返回后不应残留句柄
        let package = DataPackage::open_path(&db_path).unwrap();
        let _ = package.get_meta().unwrap();
        let _ = package.load_entries().unwrap();
        let _ = package.load_all().unwrap();
        let _ = package.entry_count().unwrap();
        assert!(!is_file_open(&db_path));
        drop(package);

        let _ = fs::remove_file(db_path);
        let _ = fs::remove_file(elf_path);
    }
}
