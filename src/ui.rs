use rebased_localize::{
    Cancel,
    descriptor::{Build, Compatibility},
    discovery::{self, Plugin},
    export::{self, ExportResult},
};
use rune::{App, AppHandle, AppSpec, Cx, El, ScrollSpec, TextEdit, col, row, text};
use rune_kit::{
    Button, ButtonVariant, Dialog, Field, Kit, Select, SelectAppearance, SelectOption, Switch,
    TextInput, root,
};
use std::path::PathBuf;

enum Operation {
    Idle,
    Scanning(Cancel),
    Exporting(Cancel),
    Choosing,
}
impl Operation {
    fn busy(&self) -> bool {
        !matches!(self, Self::Idle)
    }
}

struct State {
    unrestricted: bool,
    extra_roots: Vec<PathBuf>,
    handle: Option<AppHandle<State>>,
    plugins: Vec<Plugin>,
    locale: String,
    selected: Option<String>,
    target: TextEdit,
    output: TextEdit,
    operation: Operation,
    status: String,
    notices: Vec<String>,
    error: Option<String>,
    result: Option<ExportResult>,
    picker: Option<&'static str>,
    confirm: bool,
    manual_language: bool,
    manual_source: bool,
    manual_target: bool,
}
impl Default for State {
    fn default() -> Self {
        Self {
            unrestricted: false,
            extra_roots: Vec::new(),
            handle: None,
            plugins: Vec::new(),
            locale: String::new(),
            selected: None,
            target: TextEdit::new(""),
            output: TextEdit::new(discovery::default_output().to_string_lossy()),
            operation: Operation::Idle,
            status: "准备扫描本机 JetBrains IDE".into(),
            notices: Vec::new(),
            error: None,
            result: None,
            picker: None,
            confirm: false,
            manual_language: false,
            manual_source: false,
            manual_target: false,
        }
    }
}
fn id(plugin: &Plugin) -> String {
    plugin.directory.to_string_lossy().into_owned()
}
impl State {
    fn languages(&self) -> Vec<String> {
        let mut langs: Vec<_> = self
            .plugins
            .iter()
            .map(|p| p.descriptor.locale.clone())
            .collect();
        langs.sort();
        langs.dedup();
        langs.sort_by_key(|l| (l != "zh-CN", l.clone()));
        langs
    }
    fn sources(&self) -> Vec<&Plugin> {
        let mut sources: Vec<_> = self
            .plugins
            .iter()
            .filter(|p| p.descriptor.locale == self.locale)
            .collect();
        sources.sort_by(|a, b| (&a.ide_name, &a.directory).cmp(&(&b.ide_name, &b.directory)));
        sources
    }
    fn selected(&self) -> Option<&Plugin> {
        self.plugins
            .iter()
            .find(|p| Some(id(p)) == self.selected && p.descriptor.locale == self.locale)
    }
    fn reconcile(&mut self) {
        let langs = self.languages();
        if !self.manual_language || !langs.contains(&self.locale) {
            self.locale = langs.first().cloned().unwrap_or_default();
        }
        if !self.manual_source || self.selected().is_none() {
            self.selected = self.sources().first().map(|p| id(p));
        }
    }
    fn valid_target(&self) -> bool {
        self.unrestricted
            || self.target.text.trim().is_empty()
            || Build::parse(&self.target.text).is_some()
    }
    fn can_export(&self) -> bool {
        !self.operation.busy()
            && self.selected().is_some()
            && self.valid_target()
            && !self.output.text.trim().is_empty()
    }
    fn scan(&mut self, extra: Option<PathBuf>) {
        if self.operation.busy() {
            return;
        }
        let Some(handle) = self.handle.clone() else {
            return;
        };
        if let Some(extra) = extra
            && !self.extra_roots.contains(&extra)
        {
            self.extra_roots.push(extra);
        }
        let extra_roots = self.extra_roots.clone();
        let cancel = Cancel::default();
        self.operation = Operation::Scanning(cancel.clone());
        self.plugins.clear();
        self.notices.clear();
        self.result = None;
        self.error = None;
        self.picker = None;
        self.status = "正在扫描 JetBrains IDE 与内置语言包…".into();
        let spawn = rune::task::spawn("scan IDE language packs", move || {
            let mut roots = discovery::roots();
            roots.splice(0..0, extra_roots);
            let stream = handle.clone();
            let result = discovery::scan(&roots, &cancel, move |plugin| {
                stream.update(move |s, tx| {
                    s.plugins.push(plugin);
                    s.reconcile();
                    s.status = format!("扫描中 · 已发现 {} 个语言包", s.plugins.len());
                    tx.instant();
                });
            });
            handle.update(move |s, tx| {
                match result {
                    Ok(scan) => {
                        s.plugins = scan.plugins;
                        s.notices = scan.notices;
                        if !s.manual_target {
                            s.target = TextEdit::new(scan.target_build);
                        }
                        s.reconcile();
                        s.status = if s.plugins.is_empty() {
                            "未发现语言包，可添加 IDE 安装目录后重试".into()
                        } else {
                            format!(
                                "扫描完成 · {} 个语言包 · {} 种语言",
                                s.plugins.len(),
                                s.languages().len()
                            )
                        };
                    }
                    Err(e) => {
                        s.status = format!("{e:#}");
                    }
                }
                s.operation = Operation::Idle;
                tx.instant();
            });
        });
        if let Err(e) = spawn {
            self.operation = Operation::Idle;
            self.error = Some(e.to_string());
        }
    }
    fn request_export(&mut self) {
        if !self.can_export() {
            return;
        }
        if !self.unrestricted
            && self.selected().is_some_and(|p| {
                p.descriptor.compatibility(&self.target.text) == Compatibility::Outside
            })
        {
            self.confirm = true;
            self.picker = None;
        } else {
            self.export(false);
        }
    }
    fn export(&mut self, allow: bool) {
        self.confirm = false;
        if !self.can_export() {
            return;
        }
        let Some(handle) = self.handle.clone() else {
            return;
        };
        let Some(plugin) = self.selected().cloned() else {
            return;
        };
        let output = PathBuf::from(self.output.text.trim());
        let target = self.target.text.clone();
        let unrestricted = self.unrestricted;
        let cancel = Cancel::default();
        self.operation = Operation::Exporting(cancel.clone());
        self.result = None;
        self.error = None;
        self.status = "正在复制、打包并校验全部文件…".into();
        let spawn = rune::task::spawn("export verified language pack", move || {
            let result = export::export_with_options(
                &plugin,
                &output,
                export::ExportOptions {
                    target: &target,
                    allow_outside: allow,
                    unrestricted,
                },
                &cancel,
            );
            handle.update(move |s, _| {
                s.operation = Operation::Idle;
                match result {
                    Ok(result) => {
                        s.status = "导出完成 · 全部文件校验通过".into();
                        s.result = Some(result);
                    }
                    Err(e) => {
                        s.status = "导出未完成".into();
                        s.error = Some(format!("{e:#}"));
                    }
                }
            });
        });
        if let Err(e) = spawn {
            self.operation = Operation::Idle;
            self.error = Some(e.to_string());
        }
    }
    fn choose(&mut self, output: bool) {
        if self.operation.busy() {
            return;
        }
        let Some(handle) = self.handle.clone() else {
            return;
        };
        self.operation = Operation::Choosing;
        let spawn = rune::task::spawn("choose directory", move || {
            let chosen = rfd::FileDialog::new()
                .set_title(if output {
                    "选择输出目录"
                } else {
                    "选择 IDE 或安装目录"
                })
                .pick_folder();
            handle.update(move |s, _| {
                s.operation = Operation::Idle;
                if let Some(path) = chosen {
                    if output {
                        s.output = TextEdit::new(path.to_string_lossy());
                    } else {
                        s.scan(Some(path));
                    }
                }
            });
        });
        if let Err(e) = spawn {
            self.operation = Operation::Idle;
            self.error = Some(e.to_string());
        }
    }
    fn cancel(&mut self) {
        match &self.operation {
            Operation::Scanning(c) | Operation::Exporting(c) => {
                c.cancel();
                self.status = "正在取消并清理暂存文件…".into();
            }
            _ => (),
        }
    }
    fn reveal(&mut self) {
        let Some(path) = self
            .result
            .as_ref()
            .and_then(|r| r.path.parent())
            .map(PathBuf::from)
        else {
            return;
        };
        let Some(handle) = self.handle.clone() else {
            return;
        };
        let _ = rune::task::spawn("open export folder", move || {
            if let Err(e) = open::that(path) {
                handle.update(move |s, _| s.error = Some(e.to_string()));
            }
        });
    }
    fn copy_hash(&mut self) {
        let Some(hash) = self.result.as_ref().map(|r| r.sha256.clone()) else {
            return;
        };
        let Some(handle) = self.handle.clone() else {
            return;
        };
        let _ = rune::task::spawn("copy SHA-256", move || {
            let result = arboard::Clipboard::new().and_then(|mut c| c.set_text(hash));
            handle.update(move |s, _| match result {
                Ok(()) => s.status = "SHA-256 已复制".into(),
                Err(e) => s.error = Some(e.to_string()),
            });
        });
    }
}

fn caption(label: impl Into<String>, k: &Kit) -> El {
    text(label)
        .font(k.ty.text_small)
        .color(k.c.text_muted)
        .w_full()
}
fn panel(k: &Kit) -> El {
    col()
        .w_full()
        .padding(20.0)
        .gap(12.0)
        .radius(12.0)
        .fill(k.c.bg_base)
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    let k = Kit::neutral(cx.system_dark());
    let mut layer = Vec::new();
    let languages = s.languages();
    let language = Select::new("language", &languages)
        .label("语言")
        .current(Some(&s.locale))
        .appearance(SelectAppearance::Field)
        .open(s.picker == Some("language"))
        .on_toggle(|s: &mut State| {
            s.picker = if s.picker == Some("language") {
                None
            } else {
                Some("language")
            }
        })
        .on_close(|s: &mut State| s.picker = None)
        .on_choose(|s: &mut State, value, _| {
            s.locale = value.into();
            s.manual_language = true;
            s.manual_source = false;
            s.selected = s.sources().first().map(|p| id(p));
            s.picker = None;
        })
        .build(&k, &mut layer)
        .w_full();
    let options: Vec<_> = s
        .sources()
        .iter()
        .map(|p| {
            SelectOption::new(id(p), format!("{} · {}", p.ide_name, p.descriptor.version))
                .detail(p.directory.to_string_lossy())
        })
        .collect();
    let source = Select::options("source", options)
        .label("来源 IDE")
        .current(s.selected.as_deref())
        .appearance(SelectAppearance::Field)
        .open(s.picker == Some("source"))
        .on_toggle(|s: &mut State| {
            s.picker = if s.picker == Some("source") {
                None
            } else {
                Some("source")
            }
        })
        .on_close(|s: &mut State| s.picker = None)
        .on_choose(|s: &mut State, value, _| {
            s.selected = Some(value.into());
            s.manual_source = true;
            s.picker = None;
        })
        .build(&k, &mut layer)
        .w_full();
    let mut pack = panel(&k)
        .child(
            text("01  选择语言包")
                .font(k.ty.ui_medium)
                .color(k.c.text_base),
        )
        .child(
            row()
                .w_full()
                .gap(16.0)
                .child(
                    Field::new()
                        .label("语言")
                        .control(language)
                        .build(&k)
                        .grow(1.0),
                )
                .child(
                    Field::new()
                        .label("来源 IDE")
                        .control(source)
                        .build(&k)
                        .grow(2.0),
                ),
        );
    if let Some(p) = s.selected() {
        pack = pack
            .child(caption(
                format!(
                    "{} · {} · 源构建 {}",
                    p.descriptor.name, p.descriptor.id, p.build
                ),
                &k,
            ))
            .child(caption(p.directory.to_string_lossy(), &k));
    } else {
        pack = pack.child(caption(
            "扫描已安装的 JetBrains IDE，或添加自定义安装目录。默认优先选择中文。",
            &k,
        ));
    }
    let target = TextInput::new(&s.target)
        .read_only(s.unrestricted)
        .label("目标平台构建号")
        .placeholder("自动检测，或输入 RB-262.10968.63")
        .width(None)
        .on_edit(|s: &mut State| &mut s.target)
        .on_change(|s: &mut State, _| s.manual_target = true)
        .build(&k)
        .key("target-build");
    let mut target_field = Field::new()
        .label("目标平台构建号")
        .suffix(if s.unrestricted {
            "通用包模式忽略此字段。"
        } else {
            "留空时原样导出。构建范围匹配后，仍需由目标 IDE 检查运行兼容性。"
        })
        .control(target);
    if !s.valid_target() {
        target_field = target_field.error("请输入有效的 JetBrains 构建号，如 262.10968.63");
    }
    let mut target_panel = panel(&k)
        .child(
            text("02  检查目标版本")
                .font(k.ty.ui_medium)
                .color(k.c.text_base),
        )
        .child(Switch::new(s.unrestricted).label("忽略构建版本限制")
            .disabled(matches!(s.operation, Operation::Exporting(_)))
            .on_toggle(|s: &mut State| { s.unrestricted = !s.unrestricted; s.confirm = false; })
            .build(&k).key("unrestricted"))
        .child(caption(if s.unrestricted { "通用包：最低构建设为 0，移除最高及严格上限，不使用目标构建号。仍需由 Rebased 检查依赖及实际运行兼容性。" } else { "开启后导出不限构建版本的通用包；仅修改导出副本。" }, &k))
        .child(target_field.build(&k));
    if let Some(p) = s.selected() {
        let d = &p.descriptor;
        let compatibility = d.compatibility(&s.target.text);
        target_panel = target_panel.child(
            text(format!(
                "{}  ·  {} – {}{}",
                if s.unrestricted {
                    "通用包 · 来源声明"
                } else {
                    compatibility.label()
                },
                if d.since.is_empty() { "…" } else { &d.since },
                if d.until.is_empty() { "…" } else { &d.until },
                if d.strict_until.is_empty() {
                    String::new()
                } else {
                    format!(" · 严格上限 {}", d.strict_until)
                }
            ))
            .font(k.ty.text_small)
            .color(
                if !s.unrestricted && compatibility == Compatibility::Outside {
                    k.c.warning.icon
                } else {
                    k.c.text_muted
                },
            ),
        );
        if !d.dependencies.is_empty() {
            target_panel =
                target_panel.child(caption(format!("依赖：{}", d.dependencies.join("、")), &k));
        }
    }
    let output = TextInput::new(&s.output)
        .label("输出目录")
        .width(None)
        .on_edit(|s: &mut State| &mut s.output)
        .build(&k)
        .key("output-path")
        .grow(1.0);
    let output_panel = panel(&k)
        .child(
            text("03  导出插件")
                .font(k.ty.ui_medium)
                .color(k.c.text_base),
        )
        .child(
            Field::new()
                .label("输出目录")
                .control(
                    row().w_full().gap(8.0).child(output).child(
                        Button::new("浏览…")
                            .disabled(s.operation.busy())
                            .on_press(|s: &mut State| s.choose(true))
                            .build(&k)
                            .key("choose-output"),
                    ),
                )
                .build(&k),
        )
        .child(caption("每次生成独立 ZIP，并检查全部文件及 SHA-256。", &k));
    let mut content = col()
        .w_full()
        .gap(16.0)
        .child(pack)
        .child(target_panel)
        .child(output_panel);
    if let Some(result) = &s.result {
        let mut card = panel(&k)
            .child(
                text("插件已就绪")
                    .font(k.ty.ui_medium)
                    .color(k.c.success.icon),
            )
            .child(caption(result.path.to_string_lossy(), &k))
            .child(caption(
                format!(
                    "{} 个文件 · {:.2} MiB",
                    result.files,
                    result.bytes as f64 / 1048576.0
                ),
                &k,
            ))
            .child(caption(format!("SHA-256  {}", result.sha256), &k));
        card = card.child(caption("在 Rebased 的 Settings → Plugins → Install Plugin from Disk 中选择此 ZIP，按提示重启。", &k));
        if let Some(range) = &result.patched_range {
            card = card.child(caption(format!("构建范围已改写为 {range}"), &k));
        }
        card = card.child(
            row()
                .gap(8.0)
                .child(
                    Button::new("打开输出目录")
                        .on_press(State::reveal)
                        .build(&k)
                        .key("reveal"),
                )
                .child(
                    Button::new("复制 SHA-256")
                        .on_press(State::copy_hash)
                        .build(&k)
                        .key("copy-hash"),
                ),
        );
        content = content.child(card);
    }
    if !s.notices.is_empty() {
        content = content.child(
            panel(&k)
                .child(caption(format!("扫描提示（{}）", s.notices.len()), &k))
                .children(s.notices.iter().map(|n| caption(n.clone(), &k))),
        );
    }
    let header = row()
        .w_full()
        .gap(12.0)
        .child(
            col()
                .grow(1.0)
                .gap(5.0)
                .child(
                    text("Rebased Localize")
                        .font(rune::tok::type_::TITLE)
                        .color(k.c.text_base),
                )
                .child(caption("从本机 JetBrains IDE 提取语言包", &k)),
        )
        .child(
            Button::new("添加 IDE…")
                .disabled(s.operation.busy())
                .on_press(|s: &mut State| s.choose(false))
                .build(&k)
                .key("add-ide"),
        )
        .child(
            Button::new("重新扫描")
                .disabled(s.operation.busy())
                .on_press(|s: &mut State| s.scan(None))
                .build(&k)
                .key("scan"),
        );
    let footer = row()
        .w_full()
        .gap(12.0)
        .child(
            text(&s.status)
                .role("status")
                .font(k.ty.text_small)
                .color(k.c.text_muted)
                .grow(1.0),
        )
        .child(
            Button::new("取消")
                .disabled(!matches!(
                    s.operation,
                    Operation::Scanning(_) | Operation::Exporting(_)
                ))
                .on_press(State::cancel)
                .build(&k)
                .key("cancel"),
        )
        .child(
            Button::new("导出插件 ZIP")
                .variant(ButtonVariant::Contrast)
                .disabled(!s.can_export())
                .on_press(State::request_export)
                .build(&k)
                .key("export"),
        );
    let body = col()
        .w_full()
        .h_full()
        .padding(24.0)
        .gap(20.0)
        .fill(k.c.page)
        .child(header)
        .child(
            content
                .key("content")
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                }),
        )
        .child(footer);
    Dialog::new("outside-confirm", "目标构建号超出声明范围").open(s.confirm).fit()
        .description("继续后将改写导出副本的构建范围，并移除严格上限。来源 IDE 文件保持原样；这不能保证目标 IDE 的运行兼容性。")
        .on_close(|s: &mut State| s.confirm = false)
        .footer(row().gap(8.0).child(Button::new("返回检查").on_press(|s: &mut State| s.confirm = false).build(&k).key("back"))
            .child(Button::new("改写并导出").variant(ButtonVariant::Contrast).on_press(|s: &mut State| s.export(true)).build(&k).key("confirm-export")))
        .build(&k, &mut layer);
    Dialog::new("error-dialog", "操作未完成")
        .fit()
        .open(s.error.is_some())
        .description(s.error.as_deref().unwrap_or(""))
        .on_close(|s: &mut State| s.error = None)
        .build(&k, &mut layer);
    root(body, layer)
}

fn demo(s: &mut State) {
    let xml = br#"<idea-plugin><id>com.intellij.zh</id><name>Chinese Language Pack</name><version>262.10968.63</version><idea-version since-build="262" until-build="262.*"/><extensions><languageBundle locale="zh-CN" displayName="Chinese"/></extensions></idea-plugin>"#;
    s.plugins = vec![Plugin {
        directory: PathBuf::from("JetBrains/RustRover/plugins/localization-zh"),
        ide: PathBuf::from("JetBrains/RustRover"),
        ide_name: "RustRover".into(),
        build: "RR-262.10968.63".into(),
        descriptor: rebased_localize::descriptor::Descriptor::parse(xml)
            .unwrap()
            .unwrap(),
    }];
    s.target = TextEdit::new("RB-262.10968.63");
    s.output = TextEdit::new("Downloads/Rebased Localize");
    s.reconcile();
    s.status = "扫描完成 · 1 个语言包 · 1 种语言".into();
}
fn spec() -> AppSpec<State> {
    AppSpec {
        min_size: Some((720.0, 620.0)),
        scenes: &[
            ("ready", demo),
            ("exported", |s| {
                demo(s);
                s.result = Some(ExportResult {
                    path: PathBuf::from(
                        "Downloads/Rebased Localize/localization-zh-any-build-example.zip",
                    ),
                    sha256: "0123456789abcdef".repeat(4),
                    files: 3,
                    bytes: 8 * 1024 * 1024,
                    patched_range: Some("不限构建版本".into()),
                });
                s.status = "导出完成 · 全部文件校验通过".into();
            }),
            ("unrestricted", |s| {
                demo(s);
                s.unrestricted = true;
            }),
            ("outside", |s| {
                demo(s);
                s.target = TextEdit::new("RB-263.1");
            }),
            ("confirm", |s| {
                demo(s);
                s.target = TextEdit::new("RB-263.1");
                s.confirm = true;
            }),
            ("invalid", |s| {
                demo(s);
                s.target = TextEdit::new("invalid");
            }),
            ("error", |s| {
                s.error = Some("输出目录不可写，请选择其他位置。".into());
            }),
        ],
        ..AppSpec::new("Rebased Localize", (900.0, 820.0), State::default, view)
    }
}
pub fn run() {
    let app = App::new(spec());
    let handle = app.handle();
    let ready = handle.clone();
    app.init(move || State {
        handle: Some(handle.clone()),
        ..State::default()
    })
    .on_ready(move |_| {
        ready.update(|s, _| s.scan(None));
    })
    .run();
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};
    #[test]
    fn export_requires_valid_build_and_outside_range_requires_confirmation() {
        let mut s = State::default();
        demo(&mut s);
        s.target = TextEdit::new("RB-263.1");
        let mut rt = Runtime::new(
            s,
            view,
            (900.0, 820.0),
            Env {
                system_dark: false,
                scale: 1.0,
            },
        );
        rt.frame(0.0);
        let (x, y) = rt.find("export").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.1);
        assert!(rt.state.confirm);
        let (x, y) = rt.find("back").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.1);
        assert!(!rt.state.confirm);
        let (x, y) = rt.find("unrestricted").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.1);
        assert!(rt.state.unrestricted);
        assert!(rt.state.can_export());
        rt.state.target = TextEdit::new("bad");
        assert!(rt.state.can_export());
        rt.state.unrestricted = false;
        assert!(!rt.state.can_export());
        rt.state.unrestricted = true;
        rt.state.target = TextEdit::new("RB-999.1");
        rt.state.request_export();
        assert!(
            !rt.state.confirm,
            "explicit unrestricted mode bypasses the version confirmation"
        );
    }
}
