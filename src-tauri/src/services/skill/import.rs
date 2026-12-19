//! 扫描各 agent 的真实 Skill 目录，并把仓库里还没有的 Skill 移动到 CC Switch SSOT。
//!
//! 与旧版兼容导入（复制到 SSOT、原目录不动）不同，这一流程以 SSOT 为唯一事实源：
//! 真实目录移动进仓库，再仅为用户选中的 agent 建立指向 SSOT 的链接。

use super::*;
use anyhow::bail;
use std::sync::atomic::AtomicU64;

static IMPORT_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn next_import_temp(parent: &Path) -> PathBuf {
    let seq = IMPORT_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    parent.join(format!(".ccs-import-{:x}-{:x}-{seq:x}", std::process::id(), nanos))
}

struct ImportLocation {
    labels: Vec<String>,
    path: PathBuf,
}

/// 一个导入事务只保留回滚必需的原始位置；提交时再清理旧副本。
struct ImportTransaction {
    dest: PathBuf,
    canonical: PathBuf,
    moved_to_repo: bool,
    cross_volume: bool,
    backups: Vec<(PathBuf, PathBuf)>,
    created: Vec<PathBuf>,
}

impl ImportTransaction {
    fn rollback(&mut self) -> Vec<String> {
        let mut errors = Vec::new();
        // 先移除新建的链接/兼容副本，恢复原路径前不能留下同名占位。
        for path in self.created.drain(..).rev() {
            if path.exists() || SkillService::is_symlink(&path) {
                if let Err(error) = SkillService::remove_path(&path) {
                    errors.push(format!("移除 {} 失败: {error}", path.display()));
                }
            }
        }
        // 跨卷导入时 dest 是复制出的新副本。先删它，才能用同卷隐藏备份
        // 原样恢复 canonical；若删除失败仍会尝试恢复备份，至少不丢原数据。
        if self.moved_to_repo && self.cross_volume {
            if self.dest.exists() || SkillService::is_symlink(&self.dest) {
                if let Err(error) = SkillService::remove_path(&self.dest) {
                    errors.push(format!("移除跨卷导入的新副本失败 {}: {error}", self.dest.display()));
                }
            }
        }
        // 备份与源目录同卷，只做原子重命名；若不慎留下同名项，宁可不覆盖。
        for (original, backup) in self.backups.drain(..).rev() {
            if !backup.exists() && !SkillService::is_symlink(&backup) {
                errors.push(format!("找不到待恢复副本: {}", backup.display()));
                continue;
            }
            if original.exists() || SkillService::is_symlink(&original) {
                errors.push(format!("原位置已被占用，未覆盖: {}", original.display()));
                continue;
            }
            if let Err(error) = fs::rename(&backup, &original) {
                errors.push(format!("恢复 {} 失败: {error}", original.display()));
            }
        }
        if self.moved_to_repo && !self.cross_volume {
            if self.canonical.exists() || SkillService::is_symlink(&self.canonical) {
                errors.push(format!(
                    "原位置已被占用，无法把仓库副本移回: {}",
                    self.canonical.display()
                ));
            } else if let Err(error) = fs::rename(&self.dest, &self.canonical) {
                errors.push(format!(
                    "把仓库副本移回 {} 失败: {error}",
                    self.canonical.display()
                ));
            }
        }
        errors
    }

    fn commit(mut self) {
        for (_, backup) in self.backups.drain(..) {
            if backup.exists() {
                if let Err(error) = fs::remove_dir_all(&backup) {
                    // 导入本身与 SSOT 已提交；隐藏的旧副本不会再次被扫描，
                    // 保留它比为清理失败回滚已成功的仓库目录更安全。
                    log::warn!("Skill 已导入，但清理旧副本 {} 失败: {error}", backup.display());
                }
            }
        }
    }
}

impl SkillService {
    /// 所有 agent 的 Skills 根目录（排除当前 SSOT 自己），标签与现有 UnmanagedSkill 兼容。
    fn agent_skill_roots(ssot_dir: &Path) -> Vec<(String, PathBuf)> {
        let mut roots = Vec::new();
        for app in AppType::all() {
            let Ok(dir) = Self::get_app_skills_dir(&app) else {
                continue;
            };
            if Self::paths_alias(&dir, ssot_dir) {
                continue;
            }
            roots.push((app.as_str().to_string(), dir));
        }
        if let Some(agents_dir) = get_agents_skills_dir() {
            if !Self::paths_alias(&agents_dir, ssot_dir) {
                roots.push(("agents".to_string(), agents_dir));
            }
        }
        roots
    }

    /// SSOT 中已有的真实 Skill 目录名；链接/失效项不算仓库里已有。
    fn repository_skill_names(ssot_dir: &Path) -> HashSet<String> {
        let mut names = HashSet::new();
        let Ok(entries) = fs::read_dir(ssot_dir) else {
            return names;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            if Self::is_symlink(&path) || !path.is_dir() {
                continue;
            }
            names.insert(name);
        }
        names
    }

    fn scan_missing_at(ssot_dir: &Path) -> Result<Vec<UnmanagedSkill>> {
        let repository = Self::repository_skill_names(ssot_dir);
        let roots = Self::agent_skill_roots(ssot_dir);
        let mut found: HashMap<String, UnmanagedSkill> = HashMap::new();
        let mut locations: HashMap<String, Vec<ImportLocation>> = HashMap::new();
        let mut seen_paths: HashMap<String, HashSet<PathBuf>> = HashMap::new();

        for (label, root) in &roots {
            let Ok(entries) = fs::read_dir(root) else {
                continue;
            };
            for entry in entries.flatten() {
                let directory = entry.file_name().to_string_lossy().to_string();
                if directory.starts_with('.') || repository.contains(&directory) {
                    continue;
                }
                let path = entry.path();
                // 只收真实目录：SSOT 投影（符号链接/目录联接）、外部链接和悬空链接
                // 都不是可以安全移动的 agent 本地副本。
                if Self::is_symlink(&path) {
                    continue;
                }
                let Ok(metadata) = fs::symlink_metadata(&path) else {
                    continue;
                };
                if !metadata.file_type().is_dir() {
                    continue;
                }
                let manifest = path.join("SKILL.md");
                let Ok(manifest_meta) = fs::symlink_metadata(&manifest) else {
                    continue;
                };
                if !manifest_meta.file_type().is_file() || Self::is_symlink(&manifest) {
                    continue;
                }

                let key = path.canonicalize().unwrap_or_else(|_| path.clone());
                let record_locations = seen_paths.entry(directory.clone()).or_default();
                if record_locations.insert(key.clone()) {
                    locations
                        .entry(directory.clone())
                        .or_default()
                        .push(ImportLocation {
                            labels: vec![label.clone()],
                            path: path.clone(),
                        });
                } else if let Some(copy) = locations
                    .get_mut(&directory)
                    .and_then(|copies| {
                        copies
                            .iter_mut()
                            .find(|copy| SkillService::paths_alias(&copy.path, &path))
                    })
                {
                    if !copy.labels.contains(label) {
                        copy.labels.push(label.clone());
                    }
                }
                if let Some(skill) = found.get_mut(&directory) {
                    if !skill.found_in.contains(label) {
                        skill.found_in.push(label.clone());
                    }
                } else {
                    let (name, description) = Self::read_skill_name_desc(&manifest, &directory);
                    found.insert(
                        directory.clone(),
                        UnmanagedSkill {
                            directory,
                            name,
                            description,
                            found_in: vec![label.clone()],
                            path: path.display().to_string(),
                            has_conflict: false,
                        },
                    );
                }
            }
        }

        // 同名目录出现在多个 agent 时，只有内容一致才允许合并成一个仓库副本。
        for (directory, skill) in &mut found {
            let Some(copies) = locations.get(directory) else {
                continue;
            };
            if copies.len() <= 1 {
                continue;
            }
            let first = Self::compute_dir_hash(&copies[0].path).ok();
            skill.has_conflict = match first {
                Some(hash) => copies[1..].iter().any(|copy| {
                    Self::compute_dir_hash(&copy.path).ok().as_deref() != Some(hash.as_str())
                }),
                None => true,
            };
        }

        let mut result: Vec<_> = found.into_values().collect();
        result.sort_by(|a, b| a.directory.cmp(&b.directory));
        Ok(result)
    }

    /// 扫描所有 agent 与 ~/.agents/skills，返回 SSOT 仓库里还没有的 Skills。
    ///
    /// 只读取目录与元数据；扫描不会移动、复制或删除任何 Skill。
    pub fn scan_missing_skills() -> Result<Vec<UnmanagedSkill>> {
        let _state_guard = skill_state_read_guard();
        let ssot_dir = Self::get_ssot_dir()?;
        Self::scan_missing_at(&ssot_dir)
    }

    fn import_locations_at(ssot_dir: &Path, directory: &str) -> Vec<ImportLocation> {
        let mut locations = Vec::new();
        let mut seen = HashSet::new();
        for (label, root) in Self::agent_skill_roots(ssot_dir) {
            let path = root.join(directory);
            if Self::is_symlink(&path) {
                continue;
            }
            let Ok(metadata) = fs::symlink_metadata(&path) else {
                continue;
            };
            if !metadata.file_type().is_dir() {
                continue;
            }
            let manifest = path.join("SKILL.md");
            let Ok(manifest_meta) = fs::symlink_metadata(&manifest) else {
                continue;
            };
            if !manifest_meta.file_type().is_file() || Self::is_symlink(&manifest) {
                continue;
            }
            let key = path.canonicalize().unwrap_or_else(|_| path.clone());
            if seen.insert(key) {
                locations.push(ImportLocation {
                    labels: vec![label],
                    path,
                });
            } else if let Some(existing) = locations
                .iter_mut()
                .find(|existing| Self::paths_alias(&existing.path, &path))
            {
                if !existing.labels.contains(&label) {
                    existing.labels.push(label);
                }
            }
        }
        locations
    }

    /// 导入扫描结果：移动真实目录到 SSOT，再为选中的 agent 建链接。
    ///
    /// 单个 Skill 失败会回滚它的移动/链接，不影响已选中的其他 Skill。
    pub fn import_missing_skills(
        db: &Arc<Database>,
        imports: Vec<ImportSkillSelection>,
    ) -> Result<Vec<InstalledSkill>> {
        let _state_guard = skill_state_write_guard();
        let ssot_dir = Self::get_ssot_dir()?;
        let agents_lock = parse_agents_lock();
        let mut imported = Vec::new();
        let mut failures = Vec::new();

        save_repos_from_lock(
            db,
            &agents_lock,
            imports.iter().map(|selection| selection.directory.as_str()),
        );

        for selection in imports {
            let dir_name = match Self::require_valid_directory(&selection.directory) {
                Ok(dir) => dir,
                Err(error) => {
                    failures.push(format!("{}: {error}", selection.directory));
                    continue;
                }
            };
            match Self::import_missing_one(
                db,
                &ssot_dir,
                &agents_lock,
                &dir_name,
                selection.apps,
            ) {
                Ok(skill) => imported.push(skill),
                Err(error) => {
                    log::warn!("导入本机 Skill {dir_name} 失败: {error:#}");
                    failures.push(format!("{dir_name}: {error:#}"));
                }
            }
        }

        if failures.is_empty() {
            log::info!("成功移动并导入 {} 个本机 Skills", imported.len());
            Ok(imported)
        } else {
            Err(anyhow!(
                "Imported {} Skills; {}",
                imported.len(),
                failures.join("; ")
            ))
        }
    }

    fn import_missing_one(
        db: &Arc<Database>,
        ssot_dir: &Path,
        agents_lock: &HashMap<String, LockRepoInfo>,
        dir_name: &str,
        selected_apps: SkillApps,
    ) -> Result<InstalledSkill> {
        let dest = ssot_dir.join(dir_name);
        if dest.exists() || Self::is_symlink(&dest) {
            bail!("Skill 仓库中已存在同名目录，未覆盖: {dir_name}");
        }

        let locations = Self::import_locations_at(ssot_dir, dir_name);
        if locations.is_empty() {
            bail!("各 agent 目录中未找到可移动的同名真实 Skill 目录: {dir_name}");
        }
        let canonical_hash = Self::compute_dir_hash(&locations[0].path)
            .with_context(|| format!("读取 Skill 内容失败: {dir_name}"))?;
        for copy in &locations[1..] {
            let hash = Self::compute_dir_hash(&copy.path)
                .with_context(|| format!("读取 Skill 副本失败: {}", copy.path.display()))?;
            if hash != canonical_hash {
                bail!(
                    "多个 agent 中的同名 Skill 内容不同，已拒绝自动合并: {dir_name}"
                );
            }
        }

        let canonical = locations[0].path.clone();
        let mut apps = selected_apps;
        // Pi / Omp 按各自原生目录是否存在判断启用，导入后仍保留它们的链接。
        for native in [AppType::Pi, AppType::Omp] {
            let label = native.as_str();
            let enabled = locations
                .iter()
                .any(|location| location.labels.iter().any(|found| found == label));
            apps.set_enabled_for(&native, enabled);
        }

        let mut tx = ImportTransaction {
            dest: dest.clone(),
            canonical: canonical.clone(),
            moved_to_repo: false,
            cross_volume: false,
            backups: Vec::new(),
            created: Vec::new(),
        };

        let result = (|| -> Result<InstalledSkill> {
            // 1. 第一个真实目录移动进仓库。这里不做 copy：导入后 SSOT 是唯一真实副本。
            match fs::rename(&canonical, &dest) {
                Ok(()) => {
                    tx.moved_to_repo = true;
                }
                Err(error) if error.kind() == std::io::ErrorKind::CrossesDevices => {
                    // 跨卷无法直接重命名：先在同卷把原目录原子挪成隐藏备份，
                    // 再把完整副本复制进仓库并校验哈希。原备份保留到事务提交。
                    let parent = canonical
                        .parent()
                        .ok_or_else(|| anyhow!("无效的 Skill 路径: {}", canonical.display()))?;
                    let backup = next_import_temp(parent);
                    fs::rename(&canonical, &backup).with_context(|| {
                        format!("跨卷导入前备份原目录失败: {}", canonical.display())
                    })?;
                    tx.backups.push((canonical.clone(), backup.clone()));
                    tx.cross_volume = true;

                    let staged = next_import_temp(ssot_dir);
                    let staged_result = (|| -> Result<()> {
                        Self::copy_dir_recursive(&backup, &staged)?;
                        let copied_hash = Self::compute_dir_hash(&staged)?;
                        if copied_hash != canonical_hash {
                            bail!("跨卷复制后的 Skill 内容校验不一致: {dir_name}");
                        }
                        fs::rename(&staged, &dest).with_context(|| {
                            format!("把跨卷导入副本放入仓库失败: {}", dest.display())
                        })?;
                        Ok(())
                    })();
                    if let Err(staged_error) = staged_result {
                        if staged.exists() {
                            let _ = Self::remove_path(&staged);
                        }
                        return Err(staged_error.context(format!(
                            "移动 Skill 到 CC Switch 仓库失败: {} -> {}",
                            canonical.display(),
                            dest.display()
                        )));
                    }
                    tx.moved_to_repo = true;
                }
                Err(error) => {
                    return Err(error).with_context(|| {
                        format!(
                            "移动 Skill 到 CC Switch 仓库失败: {} -> {}",
                            canonical.display(),
                            dest.display()
                        )
                    });
                }
            }

            // 2. 其余 agent 的真实副本先挪到同目录的隐藏备份。只有内容完全一致，
            //    且所有目标链接都成功建立后才会清理这些备份。
            for copy in &locations[1..] {
                let parent = copy
                    .path
                    .parent()
                    .ok_or_else(|| anyhow!("无效的 Skill 路径: {}", copy.path.display()))?;
                let backup = next_import_temp(parent);
                fs::rename(&copy.path, &backup).with_context(|| {
                    format!("移动旧副本以建立链接失败: {}", copy.path.display())
                })?;
                tx.backups.push((copy.path.clone(), backup));
            }

            // 3. 按用户勾选，为每个目标 agent 建指向 SSOT 的链接。
            for app in AppType::all() {
                if matches!(app, AppType::ClaudeDesktop) || !apps.is_enabled_for(&app) {
                    continue;
                }
                let app_dir = Self::get_distinct_app_skills_dir(ssot_dir, &app)?;
                let native = app_dir.join(dir_name);
                if tx
                    .created
                    .iter()
                    .any(|created| Self::paths_alias(created, &native))
                {
                    continue;
                }
                if native.exists() || Self::is_symlink(&native) {
                    bail!(
                        "目标位置已有同名目录或链接，拒绝覆盖: {}",
                        native.display()
                    );
                }
                fs::create_dir_all(&app_dir)?;
                // 先登记再写入：即使复制中途失败留下半成品，回滚也会清掉它。
                tx.created.push(native.clone());
                // Windows 的 AGY 扫描器会忽略目录链接；这是平台硬限制，保留真实副本。
                if Self::app_requires_copy_sync(&app) {
                    Self::copy_dir_recursive(&dest, &native)?;
                } else {
                    Self::create_symlink(&dest, &native)?;
                }
            }

            // 4. 从已落位的 SSOT 主副本解析元信息并写入数据库。
            let (name, description) = Self::read_skill_name_desc(&dest.join("SKILL.md"), dir_name);
            let (id, repo_owner, repo_name, repo_branch, readme_url) =
                build_repo_info_from_lock(agents_lock, dir_name);
            let skill = InstalledSkill {
                id,
                name,
                description,
                directory: dir_name.to_string(),
                repo_host: None,
                repo_owner,
                repo_name,
                repo_branch,
                readme_url,
                apps,
                installed_at: Utc::now().timestamp(),
                content_hash: Self::compute_dir_hash(&dest).ok(),
                updated_at: 0,
            };
            db.save_skill(&skill)
                .with_context(|| format!("保存已导入的 Skill 记录失败: {dir_name}"))?;
            Ok(skill)
        })();

        match result {
            Ok(skill) => {
                tx.commit();
                Ok(skill)
            }
            Err(error) => {
                let rollback_errors = tx.rollback();
                if rollback_errors.is_empty() {
                    Err(error)
                } else {
                    let detail = rollback_errors.join("; ");
                    log::error!("导入 {dir_name} 回滚不完整: {detail}");
                    Err(error.context(format!("自动回滚未完成，请检查原目录与隐藏备份: {detail}")))
                }
            }
        }
    }
}
