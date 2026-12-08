use anyhow::{Context, Result, ensure};
use std::cmp::Ordering;

pub const XML_LIMIT: usize = 2 * 1024 * 1024;

#[derive(Clone, Debug, Eq)]
pub struct Build(pub Vec<u64>);
impl Build {
    pub fn parse(raw: &str) -> Option<Self> {
        let mut raw = raw.trim();
        if let Some((prefix, rest)) = raw.split_once('-') {
            if prefix.is_empty() || !prefix.bytes().all(|c| c.is_ascii_alphabetic()) {
                return None;
            }
            raw = rest;
        }
        let snapshot = raw.ends_with(".SNAPSHOT");
        let core = raw.strip_suffix(".SNAPSHOT").unwrap_or(raw);
        let mut parts = Vec::new();
        for p in core.split('.') {
            if p.is_empty() || !p.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            let n = p.parse::<u64>().ok()?;
            if n == u64::MAX {
                return None;
            }
            parts.push(n);
        }
        if snapshot {
            parts.push(u64::MAX);
        }
        Some(Self(parts))
    }
    pub fn numeric(&self) -> String {
        self.0
            .iter()
            .filter(|&&p| p != u64::MAX)
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join(".")
    }
}
impl Ord for Build {
    fn cmp(&self, other: &Self) -> Ordering {
        (0..self.0.len().max(other.0.len()))
            .map(|i| {
                self.0
                    .get(i)
                    .unwrap_or(&0)
                    .cmp(other.0.get(i).unwrap_or(&0))
            })
            .find(|o| *o != Ordering::Equal)
            .unwrap_or(Ordering::Equal)
    }
}
impl PartialOrd for Build {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl PartialEq for Build {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compatibility {
    Matching,
    Unknown,
    Outside,
}
impl Compatibility {
    pub fn label(self) -> &'static str {
        match self {
            Self::Matching => "构建范围内",
            Self::Unknown => "兼容性未知",
            Self::Outside => "构建范围外",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Descriptor {
    pub id: String,
    pub name: String,
    pub version: String,
    pub locale: String,
    pub label: String,
    pub since: String,
    pub until: String,
    pub strict_until: String,
    pub dependencies: Vec<String>,
    pub xml: Vec<u8>,
}
impl Descriptor {
    pub fn without_build_limits(&self) -> Result<Self> {
        let xml = std::str::from_utf8(&self.xml)?;
        let doc = roxmltree::Document::parse(xml)?;
        let node = doc
            .root_element()
            .children()
            .find(|n| n.has_tag_name("idea-version"));
        let mut changed = xml.to_owned();
        // JetBrains requires idea-version/since-build. Zero is an effectively
        // unbounded lower baseline; omit both upper limits rather than the node.
        let declaration = "<idea-version since-build=\"0\" />";
        if let Some(node) = node {
            changed.replace_range(node.range(), declaration);
        } else {
            let end = xml[..doc.root_element().range().end]
                .rfind("</")
                .context("缺少根元素结束标签")?;
            changed.insert_str(end, declaration);
        }
        Self::parse(changed.as_bytes())?.context("移除构建范围后缺少语言声明")
    }
    pub fn parse(bytes: &[u8]) -> Result<Option<Self>> {
        ensure!(bytes.len() <= XML_LIMIT, "plugin.xml 超过 2 MiB");
        let xml = std::str::from_utf8(bytes).context("plugin.xml 必须为 UTF-8")?;
        let upper = xml.to_uppercase();
        ensure!(
            !upper.contains("<!DOCTYPE") && !upper.contains("<!ENTITY"),
            "描述符包含 DTD 或实体声明"
        );
        let doc = roxmltree::Document::parse(xml).context("plugin.xml 无法解析")?;
        let root = doc.root_element();
        if root.tag_name().name() != "idea-plugin" {
            return Ok(None);
        }
        let bundles: Vec<_> = root
            .descendants()
            .filter(|n| n.has_tag_name("languageBundle"))
            .collect();
        let mut locales: Vec<_> = bundles
            .iter()
            .filter_map(|n| n.attribute("locale"))
            .filter(|s| !s.is_empty())
            .collect();
        locales.sort();
        locales.dedup();
        if locales.is_empty() {
            return Ok(None);
        }
        ensure!(locales.len() == 1, "插件声明多种语言，无法唯一识别");
        let field = |tag: &str| {
            root.children()
                .find(|n| n.has_tag_name(tag))
                .and_then(|n| n.text())
                .unwrap_or("")
                .trim()
                .to_owned()
        };
        let name = field("name");
        let version = field("version");
        ensure!(
            !name.is_empty() && !version.is_empty(),
            "语言插件缺少名称或版本"
        );
        let ranges: Vec<_> = root
            .children()
            .filter(|n| n.has_tag_name("idea-version"))
            .collect();
        ensure!(ranges.len() <= 1, "重复的 idea-version");
        let attr = |key| {
            ranges
                .first()
                .and_then(|n| n.attribute(key))
                .unwrap_or("")
                .to_owned()
        };
        let mut dependencies = Vec::new();
        for n in root
            .children()
            .filter(|n| n.has_tag_name("depends") && n.attribute("optional") != Some("true"))
        {
            if let Some(t) = n.text().map(str::trim).filter(|s| !s.is_empty()) {
                dependencies.push(t.to_owned());
            }
        }
        for n in root
            .children()
            .filter(|n| n.has_tag_name("dependencies"))
            .flat_map(|n| n.children())
        {
            let dep = if n.has_tag_name("plugin") {
                n.attribute("id")
            } else if n.has_tag_name("module") {
                n.attribute("name")
            } else {
                None
            };
            if let Some(d) = dep {
                dependencies.push(d.to_owned());
            }
        }
        let id = field("id");
        Ok(Some(Self {
            id: if id.is_empty() { name.clone() } else { id },
            name,
            version,
            locale: locales[0].to_owned(),
            label: bundles
                .iter()
                .find(|n| n.attribute("locale") == Some(locales[0]))
                .and_then(|n| n.attribute("displayName"))
                .unwrap_or(locales[0])
                .to_owned(),
            since: attr("since-build"),
            until: attr("until-build"),
            strict_until: attr("strict-until-build"),
            dependencies,
            xml: bytes.to_vec(),
        }))
    }
    pub fn compatibility(&self, target: &str) -> Compatibility {
        let Some(target) = Build::parse(target) else {
            return Compatibility::Unknown;
        };
        if !self.since.is_empty() {
            let Some(lower) = Build::parse(&self.since) else {
                return Compatibility::Unknown;
            };
            if target < lower {
                return Compatibility::Outside;
            }
        }
        let upper = if self.strict_until.is_empty() {
            &self.until
        } else {
            &self.strict_until
        };
        if upper.is_empty() {
            return Compatibility::Matching;
        }
        if let Some(prefix) = upper.strip_suffix(".*") {
            let Some(prefix) = Build::parse(prefix) else {
                return Compatibility::Unknown;
            };
            for (i, p) in prefix.0.iter().enumerate() {
                match target.0.get(i).unwrap_or(&0).cmp(p) {
                    Ordering::Greater => return Compatibility::Outside,
                    Ordering::Less => return Compatibility::Matching,
                    Ordering::Equal => (),
                }
            }
            Compatibility::Matching
        } else {
            let Some(upper) = Build::parse(upper) else {
                return Compatibility::Unknown;
            };
            if target > upper {
                Compatibility::Outside
            } else {
                Compatibility::Matching
            }
        }
    }
    pub fn patched(&self, target: &str) -> Result<Option<Self>> {
        if self.compatibility(target) != Compatibility::Outside {
            return Ok(None);
        }
        let target = Build::parse(target).context("目标构建号无效")?;
        let since = if Build::parse(&self.since).is_some_and(|b| target < b) {
            target.numeric()
        } else {
            self.since.clone()
        };
        // A strict upper bound must also be widened when it caused the mismatch.
        let upper = if self.strict_until.is_empty() {
            &self.until
        } else {
            &self.strict_until
        };
        let above = if let Some(prefix) = upper.strip_suffix(".*") {
            Build::parse(prefix)
                .is_some_and(|b| target.0.iter().take(b.0.len()).copied().collect::<Vec<_>>() > b.0)
        } else {
            Build::parse(upper).is_some_and(|b| target > b)
        };
        let until = if above {
            format!("{}.*", target.numeric())
        } else {
            self.until.clone()
        };
        let xml = std::str::from_utf8(&self.xml)?;
        let doc = roxmltree::Document::parse(xml)?;
        let node = doc
            .root_element()
            .children()
            .find(|n| n.has_tag_name("idea-version"))
            .context("缺少 idea-version")?;
        let escape = |s: &str| {
            s.replace('&', "&amp;")
                .replace('"', "&quot;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
        };
        let replacement = format!(
            "<idea-version since-build=\"{}\" until-build=\"{}\" />",
            escape(&since),
            escape(&until)
        );
        let mut changed = xml.to_owned();
        changed.replace_range(node.range(), &replacement);
        let result = Self::parse(changed.as_bytes())?.context("改写后缺少语言声明")?;
        ensure!(
            result.compatibility(&target.numeric()) == Compatibility::Matching,
            "改写后的构建范围未覆盖目标"
        );
        Ok(Some(result))
    }
}
