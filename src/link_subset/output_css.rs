use crate::config::{CssConfig, DEFAULT_FONT_FAMILY};
use crate::contract::RunSubsetResult;
use crate::tables::fvar::FvarTable;
use crate::tables::name_table::NameTableSets;
use cn_font_proto::api_interface::output_report::{self};
use cn_font_utils::vec_u32_to_string;

use super::css::ast::{CssNode, FontFace, SrcItem, Stylesheet};
use super::css::font_weight::extract_font_weight;
use super::css::header_comment::create_header_comment;

/// 非压缩模式下 `@font-face` 内部声明的缩进空格数。
const FONT_FACE_INDENT: usize = 4;

/// CSS 渲染结果：文件内容与 reporter 需要的元信息。
pub struct CssOutput {
    pub code: String,
    pub report: output_report::Css,
}

/// 读取 name 表里的名称，去掉首尾空白后非空才视为有效。
///
/// 个别字体把 name 记录写成空串或纯空白，此时应继续回退到下一条名称。
fn non_empty_name(name_table: &NameTableSets, key: &str) -> Option<String> {
    name_table
        .get_name_first(key)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// CSS 的 `font-family`：显式配置 > `TypographicFamilyName`(ID 16)
/// > `FontFamilyName`(ID 1) > `DEFAULT_FONT_FAMILY`。
///
/// ID 16 是不带字重的排版家族名，现代多字重字体（如 Sarasa Gothic SC
/// Light）的各个字重共享同一个 ID 16，优先使用它才能让同家族的不同字重
/// 分包共用一套 `font-family`。
fn extract_font_family(css: &CssConfig, name_table: &NameTableSets) -> String {
    css.font_family
        .clone()
        .or_else(|| non_empty_name(name_table, "TypographicFamilyName"))
        .or_else(|| non_empty_name(name_table, "FontFamilyName"))
        .unwrap_or_else(|| DEFAULT_FONT_FAMILY.to_string())
}

/// `local()` 使用的已安装字体名，故意不跟随 `font-family` 改用 ID 16。
///
/// `local()` 匹配的是字体在系统里注册的安装名：传统多字重字体只把字重
/// 写进 `FontFamilyName`（如 `Sarasa Gothic SC Light`），若改用 ID 16
/// （`Sarasa Gothic SC`）匹配，浏览器可能命中同家族的错误字重。
fn extract_local_family(css: &CssConfig, name_table: &NameTableSets) -> String {
    css.font_family
        .clone()
        .or_else(|| non_empty_name(name_table, "FontFamilyName"))
        .unwrap_or_else(|| DEFAULT_FONT_FAMILY.to_string())
}

fn extract_font_style(css: &CssConfig, name_table: &NameTableSets) -> String {
    let preferred_sub_family =
        name_table.get_name_first("FontSubfamilyName").unwrap_or_else(|| {
            name_table.get_name_first("FullFontName").unwrap_or("".to_string())
        });
    css.font_style.clone().unwrap_or_else(|| {
        if is_italic(&preferred_sub_family) {
            "italic".to_string()
        } else {
            "normal".to_string()
        }
    })
}

fn generate_local_sources(css: &CssConfig, local_family: &str) -> Vec<SrcItem> {
    let locals = if css.local_family.is_empty() {
        vec![local_family.to_string()]
    } else {
        css.local_family.clone()
    };
    locals.into_iter().map(SrcItem::Local).collect()
}

fn generate_polyfill_sources(css: &CssConfig) -> Vec<SrcItem> {
    css.polyfill
        .iter()
        .map(|p| SrcItem::Url {
            url: p.name.clone(),
            format: Some(p.format.clone()),
        })
        .collect()
}

fn build_font_face(
    res: &RunSubsetResult,
    font_family: &str,
    font_style: &str,
    font_weight: &str,
    display: &str,
    locals: &[SrcItem],
    polyfills: &[SrcItem],
) -> FontFace {
    let mut src = locals.to_vec();
    src.push(SrcItem::Url {
        url: format!("./{}", res.file_name),
        format: Some("woff2".to_string()),
    });
    src.extend_from_slice(polyfills);
    FontFace {
        family: font_family.to_string(),
        src,
        style: font_style.to_string(),
        display: display.to_string(),
        weight: font_weight.to_string(),
        unicode_range: res.unicodes.clone(),
    }
}

pub fn output_css(
    css: &CssConfig,
    version: &str,
    name_table: &NameTableSets,
    fvar: Option<&FvarTable>,
    items: &[RunSubsetResult],
) -> CssOutput {
    let font_family = extract_font_family(css, name_table);
    let local_family = extract_local_family(css, name_table);
    let font_style = extract_font_style(css, name_table);
    let font_weight = extract_font_weight(css, fvar, name_table);
    let display = css.font_display.clone();

    let locals = generate_local_sources(css, &local_family);
    let polyfills = generate_polyfill_sources(css);

    let mut nodes = Vec::with_capacity(items.len());
    for res in items.iter().rev() {
        if css.comment_unicodes {
            nodes.push(CssNode::Comment(vec_u32_to_string(&res.unicodes)));
        }
        nodes.push(CssNode::FontFace(build_font_face(
            res,
            &font_family,
            &font_style,
            &font_weight,
            &display,
            &locals,
            &polyfills,
        )));
    }

    let report = output_report::Css {
        family: font_family.clone(),
        style: font_style.clone(),
        display: display.clone(),
        weight: font_weight.clone(),
    };

    let stylesheet = Stylesheet {
        header: create_header_comment(css, name_table, version),
        nodes,
    };
    CssOutput {
        code: stylesheet.render(css.compress, FONT_FACE_INDENT),
        report,
    }
}

/** 判断是否为斜体 */
fn is_italic(str: &str) -> bool {
    str.to_lowercase().contains("italic")
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::RunSubsetResult;
    use cn_font_proto::api_interface::input_template::PolyfillType;

    /// 只渲染 CSS：name 表与 fvar 固定为空，CSS 配置与分包结果由调用方给出。
    fn render_results(
        css: &CssConfig,
        results: Vec<RunSubsetResult>,
    ) -> String {
        output_css(
            css,
            env!("CARGO_PKG_VERSION"),
            &NameTableSets::default(),
            None,
            &results,
        )
        .code
    }

    fn render(css: &CssConfig, unicodes: Vec<u32>) -> String {
        render_results(
            css,
            vec![RunSubsetResult {
                unicodes,
                file_name: "test_subset.woff2".to_string(),
            }],
        )
    }

    /// 构造只含 Windows/en 记录的 name 表，键名与 `name_id_to_string` 一致
    /// （`"TypographicFamilyName"` / `"FontFamilyName"`）。
    fn name_tables(entries: &[(&str, &str)]) -> NameTableSets {
        NameTableSets {
            table: entries
                .iter()
                .map(|(name, value)| output_report::NameTable {
                    language: "en".to_string(),
                    platform: "Windows".to_string(),
                    name: name.to_string(),
                    value: value.to_string(),
                })
                .collect(),
        }
    }

    /// 渲染单个分包并返回完整结果（含 report），供家族名相关断言使用。
    fn render_full(css: &CssConfig, name_table: &NameTableSets) -> CssOutput {
        output_css(
            css,
            env!("CARGO_PKG_VERSION"),
            name_table,
            None,
            &[RunSubsetResult {
                unicodes: vec![0x4E00],
                file_name: "test_subset.woff2".to_string(),
            }],
        )
    }

    /// 关闭注释的默认配置：避免 header 里的 name 表内容干扰字符串断言。
    fn quiet_css() -> CssConfig {
        CssConfig {
            comment_base: false,
            comment_name_table: false,
            ..Default::default()
        }
    }

    /// 关闭 header（`Utc::now()` 不可复现）后的确定性 golden 配置。
    fn golden_config(compress: bool) -> CssConfig {
        CssConfig {
            font_family: Some("Golden Sans".to_string()),
            font_weight: Some("700".to_string()),
            font_style: Some("italic".to_string()),
            font_display: "swap".to_string(),
            polyfill: vec![PolyfillType {
                name: "fallback.ttf".to_string(),
                format: "truetype".to_string(),
            }],
            comment_base: false,
            comment_name_table: false,
            comment_unicodes: true,
            compress,
            ..Default::default()
        }
    }

    #[test]
    fn test_basic_output_css() {
        // 默认值全部来自 CssConfig：字体家族回退到 default_font_family。
        let css = CssConfig { comment_unicodes: true, ..Default::default() };
        let output = render(&css, vec![0x4E00, 0x4E01]); // 一丁
        assert!(output.contains("@font-face"));
        assert!(output.contains("font-family:\"default_font_family\""));
        assert!(output.contains("font-style:normal"));
        assert!(output.contains("font-weight:400"));
        assert!(output.contains("font-display:swap"));
    }

    #[test]
    fn test_custom_properties() {
        let css = CssConfig {
            font_family: Some("CustomFont".to_string()),
            font_style: Some("italic".to_string()),
            font_weight: Some("700".to_string()),
            font_display: "block".to_string(),
            ..Default::default()
        };
        let output = render(&css, vec![0x4E00, 0x4E01]); // 一丁

        assert!(output.contains("font-family:\"CustomFont\""));
        assert!(output.contains("font-style:italic"));
        assert!(output.contains("font-weight:700"));
        assert!(output.contains("font-display:block"));
    }

    /// #235 a：ID 16 与 ID 1 并存且不同 → `font-family` 用 ID 16，
    /// report 也输出新家族名。
    #[test]
    fn test_font_family_prefers_typographic_family_name() {
        let name_table = name_tables(&[
            ("FontFamilyName", "Sarasa Gothic SC Light"),
            ("TypographicFamilyName", "Sarasa Gothic SC"),
        ]);
        let output = render_full(&quiet_css(), &name_table);
        assert!(
            output.code.contains("font-family:\"Sarasa Gothic SC\""),
            "font-family 应取 ID 16，实际:\n{}",
            output.code
        );
        assert!(
            !output.code.contains("font-family:\"Sarasa Gothic SC Light\"")
        );
        assert_eq!(output.report.family, "Sarasa Gothic SC");
    }

    /// #235 b：只有 ID 1 → 用 ID 1。
    #[test]
    fn test_font_family_falls_back_to_font_family_name() {
        let name_table = name_tables(&[("FontFamilyName", "Legacy Family")]);
        let output = render_full(&quiet_css(), &name_table);
        assert!(output.code.contains("font-family:\"Legacy Family\""));
        assert_eq!(output.report.family, "Legacy Family");
    }

    /// #235 c：两条记录都没有 → `default_font_family`。
    #[test]
    fn test_font_family_falls_back_to_default() {
        let output = render_full(&quiet_css(), &NameTableSets::default());
        assert!(
            output
                .code
                .contains(&format!("font-family:\"{DEFAULT_FONT_FAMILY}\""))
        );
        assert_eq!(output.report.family, DEFAULT_FONT_FAMILY);
    }

    /// #235 d：ID 16 为空串或纯空白 → 回退 ID 1。
    #[test]
    fn test_font_family_ignores_blank_typographic_name() {
        for blank in ["", "   ", "\t\n"] {
            let name_table = name_tables(&[
                ("FontFamilyName", "Legacy Family"),
                ("TypographicFamilyName", blank),
            ]);
            let output = render_full(&quiet_css(), &name_table);
            assert!(
                output.code.contains("font-family:\"Legacy Family\""),
                "ID 16 = {blank:?} 时应回退 ID 1，实际:\n{}",
                output.code
            );
            assert_eq!(output.report.family, "Legacy Family");
        }
    }

    /// #235 e：显式 `css.font_family` 覆盖 name 表。
    #[test]
    fn test_explicit_font_family_overrides_name_table() {
        let name_table = name_tables(&[
            ("FontFamilyName", "Legacy Family"),
            ("TypographicFamilyName", "Typo Family"),
        ]);
        let css = CssConfig {
            font_family: Some("Explicit Family".to_string()),
            ..quiet_css()
        };
        let output = render_full(&css, &name_table);
        assert!(output.code.contains("font-family:\"Explicit Family\""));
        assert_eq!(output.report.family, "Explicit Family");
        // local() 继续沿用显式名称，与旧行为一致。
        assert!(output.code.contains("src:local(\"Explicit Family\")"));
    }

    /// #235 f：ID 16 ≠ ID 1 时，`local()` 仍按安装名 ID 1 匹配，
    /// 否则浏览器可能命中同家族的错误字重。
    #[test]
    fn test_local_source_keeps_legacy_font_family_name() {
        let name_table = name_tables(&[
            ("FontFamilyName", "Sarasa Gothic SC Light"),
            ("TypographicFamilyName", "Sarasa Gothic SC"),
        ]);
        let output = render_full(&quiet_css(), &name_table);
        assert!(output.code.contains("font-family:\"Sarasa Gothic SC\""));
        assert!(
            output.code.contains("src:local(\"Sarasa Gothic SC Light\")"),
            "local() 应继续使用 ID 1，实际:\n{}",
            output.code
        );
        assert!(!output.code.contains("local(\"Sarasa Gothic SC\")"));
    }

    /// `css.local_family` 非空时优先，且 `font-family` 仍是 ID 16。
    #[test]
    fn test_local_family_config_still_wins() {
        let name_table = name_tables(&[
            ("FontFamilyName", "Legacy Family"),
            ("TypographicFamilyName", "Typo Family"),
        ]);
        let css = CssConfig {
            local_family: vec!["Installed Alias".to_string()],
            ..quiet_css()
        };
        let output = render_full(&css, &name_table);
        assert!(output.code.contains("font-family:\"Typo Family\""));
        assert!(output.code.contains("src:local(\"Installed Alias\")"));
        assert!(!output.code.contains("local(\"Legacy Family\")"));
    }

    #[test]
    fn test_polyfill_generation() {
        let css = CssConfig {
            polyfill: vec![PolyfillType {
                name: "test.ttf".to_string(),
                format: "truetype".to_string(),
            }],
            ..Default::default()
        };
        let output = render(&css, vec![0x4E00, 0x4E01]); // 一丁
        print!("{}", output);
        assert!(output.contains("url(\"test.ttf\") format(\"truetype\")"));
    }

    #[test]
    fn test_compression_modes() {
        // 测试压缩模式（默认）
        let css = CssConfig { compress: true, ..Default::default() };
        let compressed_output = render(&css, vec![0x4E00]); // 一
        // assert!(!compressed_output.contains("\n")); // 不应包含换行符
        assert!(!compressed_output.contains("    ")); // 不应包含缩进空格

        // 测试非压缩模式
        let css = CssConfig { compress: false, ..Default::default() };
        let uncompressed_output = render(&css, vec![0x4E00]); // 一
        assert!(uncompressed_output.contains("\n")); // 应包含换行符
        assert!(uncompressed_output.contains("    ")); // 应包含缩进空格
        assert!(uncompressed_output.contains("font-family")); // 验证基本属性存在
    }

    #[test]
    fn test_comment_generation() {
        let css = CssConfig { comment_unicodes: true, ..Default::default() };
        let output = render(&css, vec![0x4E00, 0x4E01]); // 一丁
        assert!(output.contains("Generated By cn-font-split"));
        assert!(output.contains("一丁"));
        assert!(output.contains("U+4E00-4E01"));
    }

    #[test]
    fn test_italic_detection() {
        assert!(is_italic("Italic"));
        assert!(is_italic("Bold Italic"));
        assert!(!is_italic("Regular"));
        assert!(!is_italic("Bold"));
    }

    /// golden：压缩模式下 `@font-face` 单行、注释与 polyfill 空格按历史产物。
    #[test]
    fn test_golden_compressed() {
        let output = render(&golden_config(true), vec![0x4E00, 0x4E01]);
        let expected = concat!(
            "/* 一丁 */\n",
            "@font-face{",
            "font-family:\"Golden Sans\";",
            "src:local(\"Golden Sans\"),",
            "url(\"./test_subset.woff2\")format(\"woff2\"),",
            "url(\"fallback.ttf\") format(\"truetype\");",
            "font-style:italic;",
            "font-display:swap;",
            "font-weight:700;",
            "unicode-range:U+4E00-4E01;",
            "}",
        );
        assert_eq!(output, expected);
    }

    /// golden：非压缩模式 4 空格缩进、闭合 `}` 顶格。
    #[test]
    fn test_golden_uncompressed() {
        let output = render(&golden_config(false), vec![0x4E00, 0x4E01]);
        let expected = concat!(
            "/* 一丁 */\n",
            "@font-face{\n",
            "    font-family:\"Golden Sans\";\n",
            "    src:local(\"Golden Sans\"),",
            "url(\"./test_subset.woff2\")format(\"woff2\"),",
            "url(\"fallback.ttf\") format(\"truetype\");\n",
            "    font-style:italic;\n",
            "    font-display:swap;\n",
            "    font-weight:700;\n",
            "    unicode-range:U+4E00-4E01;\n",
            "}",
        );
        assert_eq!(output, expected);
    }

    /// golden：分包结果倒序输出，unicode 注释前置到各自规则之前。
    #[test]
    fn test_golden_multiple_subsets_reversed() {
        let css = CssConfig {
            font_family: Some("Golden Sans".to_string()),
            font_weight: Some("700".to_string()),
            font_style: Some("italic".to_string()),
            font_display: "swap".to_string(),
            comment_base: false,
            comment_name_table: false,
            comment_unicodes: true,
            compress: true,
            ..Default::default()
        };
        let results = vec![
            RunSubsetResult {
                unicodes: vec![0x4E00],
                file_name: "a.woff2".to_string(),
            },
            RunSubsetResult {
                unicodes: vec![0x4E01],
                file_name: "b.woff2".to_string(),
            },
        ];
        let output = render_results(&css, results);
        let expected = concat!(
            "/* 丁 */\n",
            "@font-face{font-family:\"Golden Sans\";",
            "src:local(\"Golden Sans\"),url(\"./b.woff2\")format(\"woff2\");",
            "font-style:italic;font-display:swap;font-weight:700;",
            "unicode-range:U+4E01;}",
            "/* 一 */\n",
            "@font-face{font-family:\"Golden Sans\";",
            "src:local(\"Golden Sans\"),url(\"./a.woff2\")format(\"woff2\");",
            "font-style:italic;font-display:swap;font-weight:700;",
            "unicode-range:U+4E00;}",
        );
        assert_eq!(output, expected);
    }
}
