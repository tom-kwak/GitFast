//! What the tool `guide` tells: how to use gf's tools well, by topic, for an
//! agent to read when it needs it (docs/AI_INTEGRATION.md §12.10).
//!
//! Each file has the front matter of a `SKILL.md`, so that the topics can be
//! served as skills one day.

const FILES: [&str; 2] = [
    include_str!("guide/lead.md"),
    include_str!("guide/integrate.md"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Topic {
    name: &'static str,
    /// What it is about, and when to read it.
    description: &'static str,
    text: &'static str,
}

/// The names of the topics.
pub fn names() -> impl Iterator<Item = &'static str> {
    topics().map(|topic| topic.name)
}

/// The text of the topic `wanted`; the list of topics when there is none of
/// that name.
pub fn read(wanted: Option<&str>) -> String {
    let wanted = wanted.map(str::trim).filter(|name| !name.is_empty());
    let found = wanted.and_then(|name| topics().find(|t| t.name.eq_ignore_ascii_case(name)));
    if let Some(topic) = found {
        return topic.text.to_owned();
    }
    let mut list = wanted.map_or_else(String::new, |name| format!("There is no topic `{name}`. "));
    list.push_str("The topics, to be named in `topic`:");
    for Topic {
        name, description, ..
    } in topics()
    {
        list.push_str(&format!("\n- {name}: {description}"));
    }
    list
}

fn topics() -> impl Iterator<Item = Topic> {
    FILES.into_iter().filter_map(parse)
}

/// `None` when the front matter is not as the tests want it.
fn parse(file: &'static str) -> Option<Topic> {
    let (head, text) = file.strip_prefix("---\n")?.split_once("\n---\n")?;
    let field = |key: &str| {
        let mut lines = head.lines();
        lines.find_map(|line| line.strip_prefix(key)?.strip_prefix(": "))
    };
    Some(Topic {
        name: field("name")?,
        description: field("description")?,
        text: text.trim(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_file_is_a_topic_that_could_be_a_skill() {
        assert_eq!(names().collect::<Vec<_>>(), ["lead", "integrate"]);
        for Topic {
            name,
            description,
            text,
        } in topics()
        {
            assert!(name.bytes().all(|b| b.is_ascii_lowercase()), "{name}");
            // Plain YAML: a colon would start a mapping.
            assert!(!description.contains(": "), "{name}");
            assert!(description.len() <= 1024, "{name}");
            // It goes into the context of whoever reads it.
            assert!(text.len() <= 3000, "{name}: {} bytes", text.len());
        }
    }

    #[test]
    fn a_topic_is_read_by_its_name_and_else_the_list() {
        assert!(read(Some("lead")).starts_with("Split\n- "));
        assert_eq!(read(Some(" Lead ")), read(Some("lead")));
        let list = read(None);
        for name in names() {
            assert!(list.contains(&format!("\n- {name}: ")), "{list}");
        }
        assert_eq!(read(Some(" ")), list);
        assert_eq!(
            read(Some("merge")),
            format!("There is no topic `merge`. {list}")
        );
    }

    /// A tool that no topic names is one that a leader does not learn of.
    #[test]
    fn the_topics_cover_the_tools() {
        let all: String = topics().map(|topic| topic.text).collect();
        for tool in crate::mcp::TOOLS {
            assert!(tool == crate::mcp::GUIDE || all.contains(tool), "{tool}");
        }
    }
}
