//! Small, purpose-built XML scanning helpers for the official Android
//! repository documents. They do not attempt to be a general XML parser.

/// Return every complete block that starts with `opening` and ends with
/// `closing`.
#[must_use]
pub fn blocks<'a>(text: &'a str, opening: &str, closing: &str) -> Vec<&'a str> {
    let mut result = Vec::new();
    let mut cursor = 0;
    while let Some(relative) = text[cursor..].find(opening) {
        let start = cursor + relative;
        let Some(open_end) = text[start..].find('>').map(|offset| start + offset) else {
            break;
        };
        let Some(close_relative) = text[open_end..].find(closing) else {
            break;
        };
        let end = open_end + close_relative + closing.len();
        result.push(&text[start..end]);
        cursor = end;
    }
    result
}

/// Return the text of the first `<tag ...>...</tag>` in `block`.
#[must_use]
pub fn tag_text(block: &str, tag: &str) -> Option<String> {
    let opening = format!("<{tag}");
    let closing = format!("</{tag}>");
    let mut cursor = 0;
    while let Some(relative) = block[cursor..].find(&opening) {
        let start = cursor + relative;
        let after_name = start + opening.len();
        let boundary = block[after_name..].chars().next();
        if !matches!(boundary, Some(character) if character == '>' || character == '/' || character.is_whitespace())
        {
            cursor = after_name;
            continue;
        }
        let open_end = block[after_name..].find('>')? + after_name;
        if block[start..=open_end].ends_with("/>") {
            cursor = open_end + 1;
            continue;
        }
        let end = block[open_end + 1..].find(&closing)? + open_end + 1;
        return Some(unescape(block[open_end + 1..end].trim()));
    }
    None
}

/// Return the value of `attribute` on the first `<tag ...>` in `block`.
#[must_use]
pub fn tag_attribute(block: &str, tag: &str, attribute: &str) -> Option<String> {
    let opening = format!("<{tag}");
    let mut cursor = 0;
    while let Some(relative) = block[cursor..].find(&opening) {
        let start = cursor + relative;
        let after_name = start + opening.len();
        let boundary = block[after_name..].chars().next();
        if !matches!(boundary, Some(character) if character == '>' || character == '/' || character.is_whitespace())
        {
            cursor = after_name;
            continue;
        }
        let end = block[after_name..].find('>')? + after_name;
        let attributes = &block[after_name..end];
        let needle = format!("{attribute}=\"");
        let value_start = attributes
            .find(&needle)
            .map(|offset| offset + needle.len())?;
        let value_end = attributes[value_start..].find('"')? + value_start;
        return Some(unescape(&attributes[value_start..value_end]));
    }
    None
}

/// Return the text of the first `<license id=...>...</license>` block.
#[must_use]
pub fn license_text(text: &str, license_id: &str) -> Option<String> {
    let opening = format!("<license id=\"{license_id}\"");
    let blocks = blocks(text, &opening, "</license>");
    let block = blocks.first()?;
    let start = block.find('>')? + 1;
    let end = block.find("</license>")?;
    Some(unescape(block[start..end].trim()))
}

#[must_use]
pub fn unescape(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find('&') {
        output.push_str(&rest[..index]);
        rest = &rest[index..];
        let Some(end) = rest.find(';') else {
            output.push_str(rest);
            return output;
        };
        let entity = &rest[1..end];
        match entity {
            "amp" => output.push('&'),
            "lt" => output.push('<'),
            "gt" => output.push('>'),
            "quot" => output.push('"'),
            "apos" => output.push('\''),
            _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                if let Ok(value) = u32::from_str_radix(&entity[2..], 16)
                    && let Some(character) = char::from_u32(value)
                {
                    output.push(character);
                }
            }
            _ if entity.starts_with('#') => {
                if let Ok(value) = entity[1..].parse::<u32>()
                    && let Some(character) = char::from_u32(value)
                {
                    output.push(character);
                }
            }
            _ => {
                output.push('&');
                output.push_str(entity);
                output.push(';');
            }
        }
        rest = &rest[end + 1..];
    }
    output.push_str(rest);
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_blocks_and_tags() {
        let text = "<root><remotePackage path=\"platform-tools\"><revision><major>37</major></revision><archive><host-os>linux</host-os></archive></remotePackage></root>";
        let packages = blocks(text, "<remotePackage", "</remotePackage>");
        assert_eq!(packages.len(), 1);
        assert_eq!(
            tag_attribute(packages[0], "remotePackage", "path").as_deref(),
            Some("platform-tools")
        );
        let archives = blocks(packages[0], "<archive>", "</archive>");
        assert_eq!(tag_text(archives[0], "host-os").as_deref(), Some("linux"));
    }

    #[test]
    fn unescapes_entities() {
        assert_eq!(
            unescape("a &amp; b &lt;c&gt; &quot;d&quot; &apos;e&apos; &#65; &#x42;"),
            "a & b <c> \"d\" 'e' A B"
        );
    }
}
