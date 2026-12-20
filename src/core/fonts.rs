//! 字体服务：系统字体枚举、`data\fonts` 本地字体加载与 egui 字体注入。

use std::collections::BTreeSet;
use std::fs;
use std::sync::Arc;

use egui::{FontData, FontDefinitions, FontFamily};
use fontdb::Database;

use super::paths::Paths;

/// 优先使用的中文字体族（按顺序匹配）。
const PREFERRED_FAMILIES: [&str; 5] = [
    "Microsoft YaHei UI",
    "Microsoft YaHei",
    "微软雅黑",
    "SimHei",
    "SimSun",
];

/// 可加载的本地字体扩展名。
const FONT_EXTENSIONS: [&str; 4] = ["ttf", "otf", "ttc", "otc"];

/// egui 中主字体的键名。
const PRIMARY_KEY: &str = "classtools-primary";
/// egui 中中文兜底字体的键名。
const FALLBACK_KEY: &str = "classtools-cjk";
/// 命名字体族的字体键名前缀。
const NAMED_KEY_PREFIX: &str = "classtools-named";

/// 字体服务。
pub struct FontService {
    db: Database,
    families: Vec<String>,
    default_family: String,
}

impl FontService {
    /// 创建服务：加载系统字体与 `data\fonts` 下的本地字体。
    pub fn new(paths: &Paths) -> Self {
        let mut service = Self {
            db: Database::new(),
            families: Vec::new(),
            default_family: String::new(),
        };
        service.db.load_system_fonts();
        if let Err(err) = service.load_local(paths) {
            log::warn!("加载本地字体失败：{err}");
        }
        service.refresh_families();
        service
    }

    /// 全部字体族（去重、升序）。
    pub fn families(&self) -> &[String] {
        &self.families
    }

    /// 默认字体族：优先中文字体，其次系统第一个字体。
    pub fn default_family(&self) -> String {
        if !self.default_family.is_empty() {
            return self.default_family.clone();
        }
        self.families
            .first()
            .cloned()
            .unwrap_or_else(|| "Microsoft YaHei UI".to_string())
    }

    /// 重新加载 `data\fonts`，返回本次新增的字体族。
    pub fn reload_local(&mut self, paths: &Paths) -> Vec<String> {
        let before = self.family_set();
        if let Err(err) = self.load_local(paths) {
            log::warn!("重新加载本地字体失败：{err}");
        }
        self.refresh_families();
        self.family_set()
            .difference(&before)
            .cloned()
            .collect::<Vec<_>>()
    }

    /// 构造 egui 字体定义：默认字体 + 一个中文兜底字体。
    pub fn build_font_definitions(&self) -> FontDefinitions {
        let family = self.default_family();
        self.build_font_definitions_for(&family)
    }

    /// 为指定字体族构造 egui 字体定义（选中字体 + 中文兜底字体）。
    pub fn build_font_definitions_for(&self, family: &str) -> FontDefinitions {
        let mut definitions = FontDefinitions::default();

        let mut keys: Vec<&str> = Vec::new();
        if let Some(data) = self.family_font_data(family) {
            definitions
                .font_data
                .insert(PRIMARY_KEY.to_string(), Arc::new(data));
            keys.push(PRIMARY_KEY);
        }
        if let Some(data) = self
            .cjk_fallback_family(family)
            .and_then(|name| self.family_font_data(&name))
        {
            definitions
                .font_data
                .insert(FALLBACK_KEY.to_string(), Arc::new(data));
            keys.push(FALLBACK_KEY);
        }

        if keys.is_empty() {
            // 没有可用字体时保留 egui 内置字体，避免界面无文字
            return definitions;
        }

        let proportional = definitions
            .families
            .entry(FontFamily::Proportional)
            .or_default();
        for (index, key) in keys.iter().enumerate() {
            let position = index.min(proportional.len());
            proportional.insert(position, (*key).to_string());
        }

        let monospace = definitions
            .families
            .entry(FontFamily::Monospace)
            .or_default();
        for key in &keys {
            monospace.push((*key).to_string());
        }

        definitions
    }

    /// 在默认字体定义基础上，为各模块追加**命名字体族**。
    ///
    /// `named` 为 `(族名, 配置字体族)`：族名为空或字体不可用时使用系统默认字体，
    /// 每个命名族都追加中文兜底字体与默认拉丁字体，保证不会因缺字 panic。
    /// 同一字体文件只注入一次，避免多个命名族重复占用内存。
    pub fn build_font_definitions_named(&self, named: &[(String, String)]) -> FontDefinitions {
        let mut definitions = self.build_font_definitions();
        let latin_fallback: Vec<String> = definitions
            .families
            .get(&FontFamily::Proportional)
            .cloned()
            .unwrap_or_default();

        let default_family = self.default_family();
        // 已注入的字体族 → 键名（首项复用默认字体，避免重复加载大字体文件）
        let mut known: Vec<(String, String)> =
            vec![(default_family.clone(), PRIMARY_KEY.to_string())];
        if let Some(fallback) = self.cjk_fallback_family(&default_family) {
            known.push((fallback, FALLBACK_KEY.to_string()));
        }

        for (name, family) in named {
            if name.trim().is_empty() {
                continue;
            }
            let family = if family.trim().is_empty() {
                default_family.clone()
            } else {
                family.clone()
            };

            let mut keys: Vec<String> = Vec::new();
            if let Some(key) = self.reserve_family(&mut definitions, &mut known, &family) {
                keys.push(key);
            }
            if let Some(fallback) = self.cjk_fallback_family(&family) {
                if let Some(key) = self.reserve_family(&mut definitions, &mut known, &fallback) {
                    keys.push(key);
                }
            }
            for key in &latin_fallback {
                if !keys.contains(key) {
                    keys.push(key.clone());
                }
            }
            if keys.is_empty() {
                // 极端情况：一个字体都取不到，保留默认比例字体作为该族内容
                continue;
            }
            definitions
                .families
                .insert(FontFamily::Name(name.as_str().into()), keys);
        }

        definitions
    }

    /// 把字体族注入字体定义（同一族只注入一次），返回可用的字体键名。
    fn reserve_family(
        &self,
        definitions: &mut FontDefinitions,
        known: &mut Vec<(String, String)>,
        family: &str,
    ) -> Option<String> {
        if let Some((_, key)) = known
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(family))
        {
            return Some(key.clone());
        }
        let data = self.family_font_data(family)?;
        let key = format!("{NAMED_KEY_PREFIX}-{}", known.len());
        definitions.font_data.insert(key.clone(), Arc::new(data));
        known.push((family.to_string(), key.clone()));
        Some(key)
    }

    /// 加载本地字体目录中的字体文件。
    fn load_local(&mut self, paths: &Paths) -> std::io::Result<()> {
        let dir = paths.fonts_dir();
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            // 目录不存在属于正常情况（首次运行尚未创建）
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(err),
        };

        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let supported = path
                .extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| FONT_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
                .unwrap_or(false);
            if !supported {
                continue;
            }
            if let Err(err) = self.db.load_font_file(&path) {
                log::warn!("加载字体 {} 失败：{err}", path.display());
            }
        }
        Ok(())
    }

    /// 刷新字体族列表与默认字体。
    fn refresh_families(&mut self) {
        self.families = self.family_set().into_iter().collect();
        self.default_family = PREFERRED_FAMILIES
            .iter()
            .find(|name| self.families.iter().any(|item| item == *name))
            .map(|name| (*name).to_string())
            .or_else(|| self.families.first().cloned())
            .unwrap_or_default();
    }

    /// 当前全部字体族（集合）。
    fn family_set(&self) -> BTreeSet<String> {
        let mut set = BTreeSet::new();
        for face in self.db.faces() {
            for (name, _language) in &face.families {
                if !name.trim().is_empty() {
                    set.insert(name.clone());
                }
            }
        }
        set
    }

    /// 取出某字体族的字体数据。
    fn family_font_data(&self, family: &str) -> Option<FontData> {
        if family.trim().is_empty() {
            return None;
        }
        let id = self
            .db
            .faces()
            .find(|face| {
                face.families
                    .iter()
                    .any(|(name, _)| name.eq_ignore_ascii_case(family))
            })?
            .id;
        self.db.with_face_data(id, |data, index| {
            let mut font = FontData::from_owned(data.to_vec());
            font.index = index;
            font
        })
    }

    /// 选取中文兜底字体（排除主字体）。
    fn cjk_fallback_family(&self, exclude: &str) -> Option<String> {
        PREFERRED_FAMILIES
            .iter()
            .filter(|name| !name.eq_ignore_ascii_case(exclude))
            .find(|name| self.families.iter().any(|item| item == *name))
            .map(|name| (*name).to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enumerates_system_fonts_and_builds_definitions() {
        let root = std::env::temp_dir().join(format!("classtools-fonts-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("创建测试目录");
        let paths = Paths::at(root);
        paths.ensure_all().expect("创建目录");

        let service = FontService::new(&paths);
        assert!(!service.families().is_empty(), "应枚举到系统字体");
        assert!(!service.default_family().is_empty());

        let definitions = service.build_font_definitions();
        assert!(!definitions.font_data.is_empty(), "应至少注入一个字体");
        assert!(
            definitions
                .families
                .get(&FontFamily::Proportional)
                .is_some_and(|list| list.contains(&PRIMARY_KEY.to_string())),
            "主字体应加入 Proportional"
        );
    }

    #[test]
    fn empty_family_name_returns_none() {
        let paths = Paths::at(std::env::temp_dir());
        let service = FontService::new(&paths);
        assert!(service.family_font_data("").is_none());
    }

    #[test]
    fn named_definitions_bind_each_family() {
        let root =
            std::env::temp_dir().join(format!("classtools-fonts-named-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("创建测试目录");
        let paths = Paths::at(root);
        paths.ensure_all().expect("创建目录");

        let service = FontService::new(&paths);
        let named = vec![
            ("countdown".to_string(), String::new()),
            ("hitokoto".to_string(), service.default_family()),
        ];
        let definitions = service.build_font_definitions_named(&named);

        for name in ["countdown", "hitokoto"] {
            let family = FontFamily::Name(name.into());
            let keys = definitions.families.get(&family).expect("命名族已绑定");
            assert!(!keys.is_empty(), "命名族应至少包含一个字体");
            assert!(
                keys.iter()
                    .all(|key| definitions.font_data.contains_key(key)),
                "命名族的字体键必须存在"
            );
        }
        // 默认字体与管理器使用的比例字体不受影响
        assert!(definitions.families.contains_key(&FontFamily::Proportional));
        assert!(
            definitions
                .families
                .get(&FontFamily::Proportional)
                .is_some_and(|list| list.contains(&PRIMARY_KEY.to_string()))
        );
    }
}
