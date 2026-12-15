//! A sticker can carry a reference without being an app message. Preserve only
//! explicit identity metadata. Never look up an original or forward raw XML.
use super::{child, leaf};
use serde_json::{json, Value};

const STICKER: i64 = 47;

#[derive(Debug, PartialEq)]
struct Reference {
    server: String,
    kind: i32,
    sender: String,
}

pub(crate) fn quoted_server(msg: &wechat_profile::Message, own: Option<&str>) -> Option<String> {
    if msg.message_type == STICKER {
        return parse(msg, own).map(|r| r.server);
    }
    super::message_app(msg)?.reference.map(|(server, _)| server)
}

pub(crate) fn sticker_reference(msg: &wechat_profile::Message, own: Option<&str>) -> Option<Value> {
    let Reference {
        server,
        kind,
        sender,
    } = parse(msg, own)?;
    let direction = own.map(|me| if sender == me { "outgoing" } else { "incoming" });
    Some(json!({"serverId":server, "type":kind, "state":"missing",
                "senderId":sender, "direction":direction}))
}

fn parse(msg: &wechat_profile::Message, own: Option<&str>) -> Option<Reference> {
    if msg.message_type != STICKER {
        return None;
    }
    let thread = msg.peer.as_deref()?;
    let content = crate::message_summary::strip_group_sender_prefix(
        Some(thread),
        msg.sender.as_deref(),
        msg.content.text.as_deref().unwrap_or_default(),
    );
    let body = reference(content, thread, own);
    let source = msg
        .source
        .text
        .as_deref()
        .and_then(|xml| reference(xml, thread, own));
    match (body, source) {
        (Some(a), Some(b)) if a != b => None,
        (a, b) => a.or(b),
    }
}

fn reference(xml: &str, thread: &str, own: Option<&str>) -> Option<Reference> {
    if xml.len() > 256 * 1024 || !xml.contains("<refermsg") {
        return None;
    }
    let doc = roxmltree::Document::parse_with_options(
        xml.trim(),
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 4096,
            ..Default::default()
        },
    )
    .ok()?;
    let root = doc.root_element();
    if root.tag_name().namespace().is_some()
        || !matches!(root.tag_name().name(), "msg" | "msgsource")
    {
        return None;
    }
    let node = child(root, "refermsg")?;
    let server = leaf(child(node, "svrid")?)?;
    let number = server.parse::<u64>().ok()?;
    let kind = leaf(child(node, "type")?)?.parse::<i32>().ok()?;
    if number == 0 || number.to_string() != server || kind <= 0 {
        return None;
    }
    let from = leaf(child(node, "fromusr")?)?;
    let sender = if crate::pats::is_group(thread) {
        if from != thread {
            return None;
        }
        leaf(child(node, "chatusr")?)?
    } else if from == thread || Some(from.as_str()) == own {
        from
    } else {
        return None;
    };
    if sender.is_empty()
        || sender.len() > 256
        || sender.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    Some(Reference {
        server,
        kind,
        sender,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_reference_only() {
        // Hand-written fixture using the existing refermsg fields in quotes.rs.
        // No assumption that every client sends them with a sticker.
        let xml = "<msgsource><refermsg><type>1</type><svrid>42</svrid><fromusr>r@chatroom</fromusr><chatusr>self</chatusr></refermsg></msgsource>";
        let read = |s: &str| reference(s, "r@chatroom", Some("self"));
        let result = read(xml).unwrap();
        assert_eq!(result.sender, "self");
        assert_eq!(result.server, "42");
        assert!(read(&xml.replace("r@chatroom", "other@chatroom")).is_none());
        assert!(read(&xml.replace("42", "0")).is_none());
        assert!(read(&xml.replace("42", "42</svrid><svrid>43")).is_none());
        assert!(read("<msg><emoji/></msg>").is_none());
    }
}
