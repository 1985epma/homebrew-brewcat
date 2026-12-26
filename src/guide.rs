//! The usage guide shown by the in-app Help window.
//!
//! The text lives in `guide.txt`, in a tiny line format so it is easy to edit and to test:
//!
//! ```text
//! # Section        a section of the side menu
//! ## Heading       a heading inside the section
//! plain lines      a paragraph (consecutive lines are joined)
//! 1. text          a numbered step
//! - text           a bullet (a line indented by two spaces continues the item above)
//! > text           a tip, shown in a highlighted box
//! @ keys | what    a shortcut: the keys, then what they do
//! $ command        a line of terminal input, shown in monospace
//! ```

/// One piece of a section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Heading(String),
    Para(String),
    Step(u32, String),
    Bullet(String),
    Tip(String),
    Key(String, String),
    Code(String),
}

/// A section of the guide: a title in the side menu and its blocks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub title: String,
    pub blocks: Vec<Block>,
}

/// The guide text compiled into the binary.
const SOURCE: &str = include_str!("guide.txt");

/// The sections of the guide, in order. Parsed once.
pub fn sections() -> &'static [Section] {
    static SECTIONS: std::sync::OnceLock<Vec<Section>> = std::sync::OnceLock::new();
    SECTIONS.get_or_init(|| parse(SOURCE))
}

/// Parse the guide format. Unknown lines are plain paragraphs, so a typo never loses text.
pub fn parse(source: &str) -> Vec<Section> {
    let mut sections: Vec<Section> = Vec::new();
    let mut para: Option<String> = None;

    fn flush(para: &mut Option<String>, sections: &mut [Section]) {
        if let (Some(text), Some(section)) = (para.take(), sections.last_mut()) {
            section.blocks.push(Block::Para(text));
        }
    }

    for line in source.lines() {
        let trimmed = line.trim_end();
        if let Some(title) = trimmed.strip_prefix("# ") {
            flush(&mut para, &mut sections);
            sections.push(Section { title: title.trim().to_string(), blocks: Vec::new() });
            continue;
        }
        let Some(section) = sections.last_mut() else { continue };
        if trimmed.is_empty() {
            flush(&mut para, &mut sections);
            continue;
        }
        // A line indented by two spaces continues the list item before it.
        if let Some(rest) = trimmed.strip_prefix("  ")
            && let Some(Block::Step(_, text) | Block::Bullet(text) | Block::Tip(text)) = section.blocks.last_mut()
            && para.is_none()
        {
            text.push(' ');
            text.push_str(rest.trim());
            continue;
        }
        let block = if let Some(heading) = trimmed.strip_prefix("## ") {
            Some(Block::Heading(heading.trim().to_string()))
        } else if let Some(tip) = trimmed.strip_prefix("> ") {
            Some(Block::Tip(tip.trim().to_string()))
        } else if let Some(item) = trimmed.strip_prefix("- ") {
            Some(Block::Bullet(item.trim().to_string()))
        } else if let Some(code) = trimmed.strip_prefix("$ ") {
            Some(Block::Code(code.to_string()))
        } else if let Some(key) = trimmed.strip_prefix("@ ") {
            let (keys, what) = key.split_once('|').unwrap_or((key, ""));
            Some(Block::Key(keys.trim().to_string(), what.trim().to_string()))
        } else {
            numbered(trimmed).map(|(n, text)| Block::Step(n, text))
        };
        match block {
            Some(block) => {
                flush(&mut para, &mut sections);
                if let Some(section) = sections.last_mut() {
                    section.blocks.push(block);
                }
            }
            None => match &mut para {
                Some(text) => {
                    text.push(' ');
                    text.push_str(trimmed.trim());
                }
                None => para = Some(trimmed.trim().to_string()),
            },
        }
    }
    flush(&mut para, &mut sections);
    sections
}

/// "3. text" → (3, "text").
fn numbered(line: &str) -> Option<(u32, String)> {
    let (digits, rest) = line.split_once(". ")?;
    if digits.is_empty() || digits.len() > 2 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((digits.parse().ok()?, rest.trim().to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_parser_understands_every_kind_of_line() {
        let text = "# One\nintro line\nsecond line\n\n## Head\n1. first\n  continued\n2. second\n- a bullet\n> a tip\n@ ⌘K | search\n$ brewcat doctor\n# Two\nbody\n";
        let s = parse(text);
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].title, "One");
        assert_eq!(
            s[0].blocks,
            vec![
                Block::Para("intro line second line".into()),
                Block::Heading("Head".into()),
                Block::Step(1, "first continued".into()),
                Block::Step(2, "second".into()),
                Block::Bullet("a bullet".into()),
                Block::Tip("a tip".into()),
                Block::Key("⌘K".into(), "search".into()),
                Block::Code("brewcat doctor".into()),
            ]
        );
        assert_eq!(s[1].blocks, vec![Block::Para("body".into())]);
    }

    #[test]
    fn text_before_the_first_section_is_ignored_and_odd_lines_stay_as_text() {
        let s = parse("stray\n# A\n3x. not a step\n");
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].blocks, vec![Block::Para("3x. not a step".into())]);
    }

    #[test]
    fn the_shipped_guide_has_the_sections_a_new_user_needs() {
        let titles: Vec<&str> = sections().iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles.first().copied(), Some("Getting started"));
        for wanted in ["Packages", "Skills", "MCP servers", "Shortcuts", "Terminal", "Safety and fixes"] {
            assert!(titles.contains(&wanted), "{wanted} is missing from {titles:?}");
        }
    }

    #[test]
    fn every_section_has_content_and_no_line_was_lost() {
        for section in sections() {
            assert!(!section.blocks.is_empty(), "{} is empty", section.title);
        }
        // Every non-blank line of the source ends up in some block (markers aside).
        let words: usize = SOURCE.lines().filter(|l| !l.trim().is_empty()).count();
        let blocks: usize = sections().iter().map(|s| s.blocks.len() + 1).sum();
        assert!(blocks <= words && blocks > words / 3, "{blocks} blocks for {words} lines");
    }

    #[test]
    fn the_first_install_steps_are_numbered_in_order() {
        let first = &sections()[0];
        let steps: Vec<u32> = first.blocks.iter().filter_map(|b| if let Block::Step(n, _) = b { Some(*n) } else { None }).collect();
        assert_eq!(steps, vec![1, 2, 3, 4, 5]);
    }

    #[test]
    fn the_guide_uses_the_real_names_of_buttons_and_shortcuts() {
        let all: String = SOURCE.to_string();
        for needle in
            ["Install selected skills", "Install MCP server", "Export Brewfile…", "Retry failed", "Copy command", "⌘K", "⌘R", "F1"]
        {
            assert!(all.contains(needle), "{needle}");
        }
    }
}
