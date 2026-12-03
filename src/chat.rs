use crate::config::{DEFAULT_TEMPERATURE, Model, TEMPERATURE_RANGE, TOP_P_RANGE};
use serde::de::{self, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use std::fmt;

pub const MAX_BODY: usize = 3 * 1024 * 1024;
const MAX_TEXT: usize = 64 * 1024;
const MAX_IMAGE_BASE64: usize = 2 * 1024 * 1024;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Chat {
    pub model: String,
    #[serde(deserialize_with = "bounded_vec::<_, 64, _>")]
    messages: Vec<Message>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stream: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stream_options: Option<StreamOptions>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    top_p: Option<f32>,
    #[serde(alias = "max_completion_tokens")]
    max_tokens: Option<u32>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct StreamOptions {
    include_usage: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Message {
    role: Role,
    content: Content,
}

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Role {
    System,
    User,
    Assistant,
}

#[derive(Serialize)]
#[serde(untagged)]
enum Content {
    Text(String),
    Parts(Vec<Part>),
}

impl<'de> Deserialize<'de> for Content {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct ContentVisitor;
        impl<'de> Visitor<'de> for ContentVisitor {
            type Value = Content;

            fn expecting(&self, fmt: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt.write_str("text or an array of content parts")
            }

            fn visit_str<E: de::Error>(self, text: &str) -> Result<Content, E> {
                Ok(Content::Text(text.to_owned()))
            }

            fn visit_string<E: de::Error>(self, text: String) -> Result<Content, E> {
                Ok(Content::Text(text))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, items: A) -> Result<Content, A::Error> {
                Bounded::<Part, 16>::read(items).map(Content::Parts)
            }
        }
        d.deserialize_any(ContentVisitor)
    }
}

struct Bounded<T, const MAX: usize>(std::marker::PhantomData<T>);

impl<'de, T: Deserialize<'de>, const MAX: usize> Bounded<T, MAX> {
    fn read<A: SeqAccess<'de>>(mut items: A) -> Result<Vec<T>, A::Error> {
        let mut out = Vec::new();
        while let Some(item) = items.next_element()? {
            if out.len() == MAX {
                return Err(de::Error::custom("too many array entries"));
            }
            out.push(item);
        }
        Ok(out)
    }
}

impl<'de, T: Deserialize<'de>, const MAX: usize> Visitor<'de> for Bounded<T, MAX> {
    type Value = Vec<T>;

    fn expecting(&self, fmt: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(fmt, "an array of at most {MAX} entries")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, items: A) -> Result<Vec<T>, A::Error> {
        Self::read(items)
    }
}

fn bounded_vec<'de, T: Deserialize<'de>, const MAX: usize, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Vec<T>, D::Error> {
    d.deserialize_seq(Bounded::<T, MAX>(std::marker::PhantomData))
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Part {
    #[serde(rename = "type")]
    kind: PartKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    image_url: Option<Image>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum PartKind {
    Text,
    ImageUrl,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Image {
    url: String,
}

impl Chat {
    pub fn parse(body: &[u8]) -> serde_json::Result<Self> {
        let body = body.strip_prefix(b"\xef\xbb\xbf").unwrap_or(body);
        serde_json::from_slice(body)
    }

    pub fn streaming(&self) -> bool {
        self.stream.unwrap_or(false)
    }

    pub fn prepare(&mut self, model: &Model) -> Result<(), &'static str> {
        let defaults = &model.generation;
        let max_tokens = self.max_tokens.unwrap_or(defaults.max_tokens);
        if !(1..model.context).contains(&max_tokens) || max_tokens > defaults.max_tokens_limit {
            return Err(
                "max_tokens must be within the model's output limit and below its context size",
            );
        }
        self.max_tokens = Some(max_tokens);
        self.temperature = Some(
            self.temperature
                .or(defaults.temperature)
                .unwrap_or(DEFAULT_TEMPERATURE),
        );
        self.top_p = self.top_p.or(defaults.top_p);
        self.validate_messages(model.projector.is_some())
    }

    fn validate_messages(&self, visual: bool) -> Result<(), &'static str> {
        if self.messages.is_empty()
            || self
                .temperature
                .is_some_and(|v| !TEMPERATURE_RANGE.contains(&v))
            || self.top_p.is_some_and(|v| !TOP_P_RANGE.contains(&v))
            || (self.stream_options.is_some() && !self.streaming())
        {
            return Err("Invalid message count, sampling parameter, or stream option");
        }
        let mut text_bytes = 0;
        let mut images = 0;
        for message in &self.messages {
            match &message.content {
                Content::Text(text) => text_bytes += text.len(),
                Content::Parts(parts) => {
                    if parts.is_empty() {
                        return Err("Invalid content part count");
                    }
                    for part in parts {
                        match (&part.kind, &part.text, &part.image_url) {
                            (PartKind::Text, Some(text), None) => text_bytes += text.len(),
                            (PartKind::ImageUrl, None, Some(image_url)) => {
                                images += 1;
                                if images > 1
                                    || !visual
                                    || message.role != Role::User
                                    || !valid_png(&image_url.url)
                                {
                                    return Err("Use one local PNG data URL with a vision model");
                                }
                            }
                            _ => return Err("Invalid content part"),
                        }
                    }
                }
            }
        }
        if text_bytes > MAX_TEXT || (text_bytes == 0 && images == 0) {
            return Err("Text is empty or exceeds 64 KiB");
        }
        Ok(())
    }
}

fn base64_digit(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

fn valid_png(url: &str) -> bool {
    let Some(encoded) = url.strip_prefix("data:image/png;base64,") else {
        return false;
    };
    let unpadded = encoded.trim_end_matches('=');
    if !(60..=MAX_IMAGE_BASE64).contains(&encoded.len())
        || encoded.len() % 4 != 0
        || encoded.len() - unpadded.len() > 2
        || !unpadded.bytes().all(|b| base64_digit(b).is_some())
    {
        return false;
    }
    let mut bytes = [0; 33];
    for (group, output) in encoded.as_bytes()[..44]
        .chunks_exact(4)
        .zip(bytes.chunks_exact_mut(3))
    {
        let [a, b, c, d] =
            [group[0], group[1], group[2], group[3]].map(|byte| base64_digit(byte).unwrap_or(0));
        output.copy_from_slice(&[(a << 2) | (b >> 4), (b << 4) | (c >> 2), (c << 6) | d]);
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    bytes[..16] == *b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR"
        && (1..=1536).contains(&width)
        && (1..=1536).contains(&height)
        && bytes[24] == 8
        && matches!(bytes[25], 2 | 6)
        && bytes[26..29] == [0, 0, 0]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_utf8_with_or_without_one_bom() {
        let json = "{\"model\":\"tiny\",\"messages\":[{\"role\":\"user\",\"content\":\"안녕하세요\"}]}\r\n";
        let body = format!("\u{feff}{json}");
        let plain = Chat::parse(json.as_bytes()).unwrap();
        let with_bom = Chat::parse(body.as_bytes()).unwrap();
        assert_eq!(
            serde_json::to_value(plain).unwrap(),
            serde_json::to_value(with_bom).unwrap()
        );
        assert!(Chat::parse(format!("\u{feff}{body}").as_bytes()).is_err());
    }

    #[test]
    fn applies_model_defaults_and_checks_request_overrides() {
        let model: Model = serde_json::from_value(serde_json::json!({
            "id": "tiny",
            "weights": {"file": "tiny.gguf", "sha256": "0".repeat(64)},
            "template": "chatml",
            "context": 512,
            "generation": {"max_tokens": 16, "max_tokens_limit": 64, "temperature": 0.7, "top_p": 0.95}
        }))
        .unwrap();
        let mut request = serde_json::json!({
            "model": "tiny",
            "messages": [{"role": "user", "content": "hi"}]
        });
        let mut chat: Chat = serde_json::from_value(request.clone()).unwrap();
        chat.prepare(&model).unwrap();
        assert_eq!(chat.max_tokens, Some(16));
        assert_eq!(chat.temperature, Some(0.7));
        assert_eq!(chat.top_p, Some(0.95));

        request["max_completion_tokens"] = 64.into();
        request["temperature"] = 0.0.into();
        let mut chat: Chat = serde_json::from_value(request.clone()).unwrap();
        chat.prepare(&model).unwrap();
        let forwarded = serde_json::to_value(chat).unwrap();
        assert_eq!(forwarded["max_tokens"], 64);
        assert_eq!(forwarded["temperature"], 0.0);
        assert!(forwarded.get("max_completion_tokens").is_none());

        request["max_tokens"] = 32.into();
        assert!(serde_json::from_value::<Chat>(request.clone()).is_err());
        request.as_object_mut().unwrap().remove("max_tokens");
        request["max_completion_tokens"] = 65.into();
        let mut chat: Chat = serde_json::from_value(request).unwrap();
        assert!(chat.prepare(&model).is_err());
    }

    #[test]
    fn restricts_fields_and_images() {
        let request = br#"{"model":"tiny","messages":[{"role":"user","content":"hi"}],"tools":[]}"#;
        assert!(serde_json::from_slice::<Chat>(request).is_err());
        let request = br#"{"model":"tiny","messages":[{"role":"user","content":[{"type":"image_url","image_url":{"url":"http://127.0.0.1/secret"}}]}]}"#;
        assert!(
            serde_json::from_slice::<Chat>(request)
                .unwrap()
                .validate_messages(true)
                .is_err()
        );
        let image = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIHWP4z8DwHwAFgAI/ScLbtAAAAABJRU5ErkJggg==";
        assert!(valid_png(image));
    }
}
