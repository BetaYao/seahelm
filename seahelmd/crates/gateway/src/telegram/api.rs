//! The Bot API methods the adapter uses, over one pooled reqwest client
//! (rustls). Every method answers `{ok, result}` or `{ok: false, error_code,
//! description}`; `call` is the one place that shape is known. The token is
//! in the URL and so never leaves this process, and no error that reaches a
//! log carries it.

use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use serde_json::{json, Value};

use super::format;

pub const HOST: &str = "https://api.telegram.org";
/// How long `getUpdates` holds the request open; Telegram answers the moment
/// something arrives, and closes it itself when this runs out.
pub const LONG_POLL_SECONDS: u64 = 50;
/// Slack past the long poll before a call is abandoned; short calls get this
/// alone.
pub const STALL_SECONDS: u64 = 15;
/// How long an upload may take: a 50 MB file over a slow link.
const UPLOAD_SECONDS: u64 = 300;
/// The most a file's caption may hold.
pub const MAX_CAPTION_LENGTH: usize = 1024;
/// The largest file a bot may upload.
pub const MAX_UPLOAD_BYTES: u64 = 50 * 1024 * 1024;
/// Bot API downloads top out at 20 MB; refuse anything larger here too.
pub const MAX_FILE_BYTES: usize = 20 * 1024 * 1024;

// MARK: wire types

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct User {
    pub id: i64,
    #[serde(default)]
    pub is_bot: Option<bool>,
    #[serde(default)]
    pub first_name: Option<String>,
    #[serde(default)]
    pub username: Option<String>,
}

impl User {
    /// What a log line or a reply calls this person.
    pub fn display_name(&self) -> String {
        if let Some(u) = self.username.as_deref().filter(|u| !u.is_empty()) {
            return format!("@{u}");
        }
        if let Some(f) = self.first_name.as_deref().filter(|f| !f.is_empty()) {
            return f.to_string();
        }
        self.id.to_string()
    }

    /// `_meta.via` for calls made on this person's behalf.
    pub fn via(&self) -> String {
        match self.username.as_deref().filter(|u| !u.is_empty()) {
            Some(u) => format!("telegram:@{u}"),
            None => format!("telegram:{}", self.id),
        }
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Chat {
    pub id: i64,
    /// `private`, `group`, `supergroup` or `channel`.
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub username: Option<String>,
}

impl Chat {
    pub fn is_private(&self) -> bool {
        self.kind == "private"
    }
}

/// The one question asked of a message being replied to: who sent it.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct ReplyTarget {
    pub message_id: i64,
    #[serde(default)]
    pub from: Option<User>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct PhotoSize {
    pub file_id: String,
    #[serde(default)]
    pub width: i64,
    #[serde(default)]
    pub height: i64,
    #[serde(default)]
    pub file_size: Option<i64>,
}

/// A voice note: Ogg Opus, as Telegram's record button makes it.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct VoiceNote {
    pub file_id: String,
    /// Seconds.
    #[serde(default)]
    pub duration: u32,
    #[serde(default)]
    pub file_size: Option<i64>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Document {
    pub file_id: String,
    #[serde(default)]
    pub file_name: Option<String>,
    #[serde(default)]
    pub mime_type: Option<String>,
    #[serde(default)]
    pub file_size: Option<i64>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct File {
    pub file_id: String,
    #[serde(default)]
    pub file_size: Option<i64>,
    #[serde(default)]
    pub file_path: Option<String>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Message {
    pub message_id: i64,
    /// Unix seconds (0 for a message Telegram no longer shows the bot).
    #[serde(default)]
    pub date: f64,
    pub chat: Chat,
    /// Absent for channel posts and for admins posting anonymously.
    #[serde(default)]
    pub from: Option<User>,
    #[serde(default)]
    pub sender_chat: Option<Chat>,
    #[serde(default)]
    pub text: Option<String>,
    /// A photo or document's note comes here, not in `text`.
    #[serde(default)]
    pub caption: Option<String>,
    #[serde(default)]
    pub photo: Option<Vec<PhotoSize>>,
    #[serde(default)]
    pub document: Option<Document>,
    #[serde(default)]
    pub voice: Option<VoiceNote>,
    #[serde(default)]
    pub reply_to_message: Option<ReplyTarget>,
}

impl Message {
    pub fn body(&self) -> Option<&str> {
        self.text.as_deref().or(self.caption.as_deref())
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct CallbackQuery {
    pub id: String,
    pub from: User,
    #[serde(default)]
    pub message: Option<Message>,
    #[serde(default)]
    pub data: Option<String>,
}

/// Stop was pressed under a streamed draft. `draft_id` is documented as an
/// integer and arrives as a string (`"62"`, seen live), so either is read.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct GenerationStopped {
    pub chat: Chat,
    #[serde(deserialize_with = "number_or_string")]
    pub draft_id: i64,
}

fn number_or_string<'de, D: Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
    match Value::deserialize(d)? {
        Value::Number(n) => n.as_i64().ok_or_else(|| serde::de::Error::custom("draft_id out of range")),
        Value::String(s) => s.trim().parse().map_err(|_| serde::de::Error::custom("draft_id is not numeric")),
        _ => Err(serde::de::Error::custom("draft_id is neither a number nor a numeric string")),
    }
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct Update {
    pub update_id: i64,
    #[serde(default)]
    pub message: Option<Message>,
    #[serde(default)]
    pub channel_post: Option<Message>,
    #[serde(default)]
    pub callback_query: Option<CallbackQuery>,
    #[serde(default)]
    pub stopped_message_generation: Option<GenerationStopped>,
}

impl Update {
    /// The one kind of message the adapter acts on; edits and reactions are
    /// not asked for (`allowed_updates`), so they never arrive.
    pub fn payload(&self) -> Option<&Message> {
        self.message.as_ref().or(self.channel_post.as_ref())
    }
}

/// An update whose body does not decode still has an id, and the id must
/// still advance the offset: otherwise one odd payload would be fetched
/// forever and wedge the poll on it.
pub fn decode_updates(result: Vec<Value>) -> Vec<Update> {
    result
        .into_iter()
        .filter_map(|v| match serde_json::from_value::<Update>(v.clone()) {
            Ok(u) => Some(u),
            Err(_) => v.get("update_id").and_then(Value::as_i64).map(|update_id| Update { update_id, ..Update::default() }),
        })
        .collect()
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct BotInfo {
    pub id: i64,
    #[serde(default)]
    pub username: Option<String>,
}

/// A button: what it says, and the token it carries back when tapped — or,
/// for a `web_app` button, the Mini App URL it opens (private chats only:
/// Telegram refuses the message in a group).
#[derive(Debug, Clone, PartialEq)]
pub struct Button {
    pub label: String,
    pub token: String,
    pub web_app: Option<String>,
}

impl Button {
    pub fn callback(label: impl Into<String>, token: impl Into<String>) -> Self {
        Button { label: label.into(), token: token.into(), web_app: None }
    }

    pub fn web_app(label: impl Into<String>, url: impl Into<String>) -> Self {
        Button { label: label.into(), token: String::new(), web_app: Some(url.into()) }
    }
}

/// One button per row: an option is a sentence, and Telegram truncates a row
/// it cannot fit rather than wrapping it.
pub fn keyboard(buttons: &[Button]) -> Value {
    Value::Array(
        buttons
            .iter()
            .map(|b| match &b.web_app {
                Some(url) => json!([{"text": format::trim_label(&b.label, 48), "web_app": {"url": url}}]),
                None => json!([{"text": format::trim_label(&b.label, 48), "callback_data": b.token}]),
            })
            .collect(),
    )
}

// MARK: errors

#[derive(Debug, Clone, PartialEq)]
pub enum ApiError {
    /// DNS, TLS, timeout, no route.
    Network(String),
    /// Telegram answered, but not with the envelope.
    BadResponse,
    /// Telegram said no.
    Api { code: i64, description: String },
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::Network(m) => write!(f, "Could not reach Telegram: {m}"),
            ApiError::BadResponse => write!(f, "Telegram returned an unexpected response"),
            ApiError::Api { code: code @ (401 | 404), description } => write!(f, "Telegram rejected the bot token ({code} {description})"),
            ApiError::Api { code: 409, description } => {
                write!(f, "Another client is already polling this bot: a webhook is set, or a second gateway is running ({description})")
            }
            ApiError::Api { code, description } => write!(f, "Telegram error {code}: {description}"),
        }
    }
}

impl ApiError {
    /// Retrying cannot help: the token is wrong. A 409 (another poller) is
    /// not here; it is usually a previous instance still shutting down.
    pub fn is_fatal(&self) -> bool {
        matches!(self, ApiError::Api { code: 401 | 404, .. })
    }

    /// The chat cannot be written to and will not come back on its own (bot
    /// removed or blocked, chat deleted): every 403 for a send, and "chat not
    /// found", which arrives as a 400.
    pub fn is_chat_gone(&self) -> bool {
        match self {
            ApiError::Api { code: 403, .. } => true,
            ApiError::Api { code: 400, description } => description.to_lowercase().contains("chat not found"),
            _ => false,
        }
    }

    pub fn is_bad_request(&self) -> bool {
        matches!(self, ApiError::Api { code: 400, .. })
    }

    /// "That edit would change nothing": the API agreeing with us.
    pub fn is_not_modified(&self) -> bool {
        matches!(self, ApiError::Api { code: 400, description } if description.contains("message is not modified"))
    }
}

// MARK: client

/// One bot, over the shared HTTP client.
#[derive(Clone)]
pub struct Bot {
    http: reqwest::Client,
    token: String,
    /// The Bot API base, `HOST` or a proxy in front of it.
    base: String,
}

/// The shared client: connections to Telegram are reused, so a reply does not
/// pay a fresh TLS handshake.
pub fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .use_rustls_tls()
        .pool_idle_timeout(Duration::from_secs(90))
        .connect_timeout(Duration::from_secs(10))
        .build()
        .unwrap_or_default()
}

impl Bot {
    /// A bot reached through `base` (`TelegramConfig::api_base`).
    pub fn with_base(http: reqwest::Client, token: impl Into<String>, base: impl Into<String>) -> Bot {
        Bot { http, token: token.into(), base: base.into() }
    }

    fn scrub(&self, message: &str) -> String {
        if self.token.is_empty() {
            message.to_string()
        } else {
            message.replace(&self.token, "<token>")
        }
    }

    pub async fn call<T: DeserializeOwned>(&self, method: &str, params: Value, timeout_secs: u64) -> Result<T, ApiError> {
        let url = format!("{}/bot{}/{method}", self.base, self.token);
        let response = self
            .http
            .post(url)
            .timeout(Duration::from_secs(timeout_secs))
            .json(&params)
            .send()
            .await
            .map_err(|e| ApiError::Network(self.scrub(&describe(e))))?;
        self.result(response).await
    }

    /// A reply's `result`, or the error its envelope describes. Not judged
    /// on the status: a 4xx carries the envelope, and its description is the
    /// useful part.
    async fn result<T: DeserializeOwned>(&self, response: reqwest::Response) -> Result<T, ApiError> {
        let body = response.bytes().await.map_err(|e| ApiError::Network(self.scrub(&describe(e))))?;
        let envelope: Value = serde_json::from_slice(&body).map_err(|_| ApiError::BadResponse)?;
        if envelope.get("ok").and_then(Value::as_bool) != Some(true) {
            return Err(ApiError::Api {
                code: envelope.get("error_code").and_then(Value::as_i64).unwrap_or(0),
                description: self.scrub(envelope.get("description").and_then(Value::as_str).unwrap_or("unknown error")),
            });
        }
        serde_json::from_value(envelope.get("result").cloned().unwrap_or(Value::Null)).map_err(|_| ApiError::BadResponse)
    }

    pub async fn get_me(&self) -> Result<BotInfo, ApiError> {
        self.call("getMe", json!({}), STALL_SECONDS).await
    }

    pub async fn get_updates(&self, offset: Option<i64>, timeout: u64) -> Result<Vec<Update>, ApiError> {
        let mut params = json!({
            "timeout": timeout,
            "limit": 100,
            // Only what the adapter acts on. A button tap is a
            // `callback_query` and arrives nowhere else; a draft's Stop is
            // `stopped_message_generation`, which Telegram drops outright
            // unless it is asked for.
            "allowed_updates": ["message", "channel_post", "callback_query", "stopped_message_generation"],
        });
        if let Some(o) = offset {
            params["offset"] = json!(o);
        }
        let raw: Vec<Value> = self.call("getUpdates", params, timeout + STALL_SECONDS).await?;
        Ok(decode_updates(raw))
    }

    /// One message; callers chunk first. Returns its id.
    pub async fn send_message(&self, chat_id: &str, text: &str, html: bool, buttons: &[Button]) -> Result<i64, ApiError> {
        let mut params = json!({
            "chat_id": chat_id,
            "text": text,
            // Agent output is full of paths and URLs; a preview under each is noise.
            "link_preview_options": {"is_disabled": true},
        });
        if html {
            params["parse_mode"] = json!("HTML");
        }
        if !buttons.is_empty() {
            params["reply_markup"] = json!({"inline_keyboard": keyboard(buttons)});
        }
        let sent: Message = self.call("sendMessage", params, STALL_SECONDS).await?;
        Ok(sent.message_id)
    }

    /// One file, uploaded: a document (sent as is), or with `photo` a
    /// picture (Telegram recompresses it and shows it inline). A caption
    /// rides along when given; callers keep it within `MAX_CAPTION_LENGTH`.
    /// Returns the message's id.
    pub async fn send_file(&self, chat_id: &str, name: &str, bytes: Vec<u8>, caption: Option<&str>, photo: bool) -> Result<i64, ApiError> {
        let (method, field) = if photo { ("sendPhoto", "photo") } else { ("sendDocument", "document") };
        let mut form = reqwest::multipart::Form::new()
            .text("chat_id", chat_id.to_string())
            .part(field, reqwest::multipart::Part::bytes(bytes).file_name(name.to_string()));
        if let Some(c) = caption.filter(|c| !c.is_empty()) {
            form = form.text("caption", c.to_string());
        }
        let url = format!("{}/bot{}/{method}", self.base, self.token);
        let response = self
            .http
            .post(url)
            .timeout(Duration::from_secs(UPLOAD_SECONDS))
            .multipart(form)
            .send()
            .await
            .map_err(|e| ApiError::Network(self.scrub(&describe(e))))?;
        let sent: Message = self.result(response).await?;
        Ok(sent.message_id)
    }

    /// Stream a partial message into a private chat: Telegram's typing
    /// preview, animated in place while `draft_id` stays the same. Private
    /// chats only (a group answers `TEXTDRAFT_PEER_INVALID`), one per chat (a
    /// different id replaces it), and it fades about 12 s after the last call
    /// (the docs say 30) and the moment the bot sends anything else there.
    pub async fn send_message_draft(&self, chat_id: &str, draft_id: i64, text: &str, html: bool, can_stop: bool) -> Result<(), ApiError> {
        let mut params = json!({"chat_id": chat_id, "draft_id": draft_id, "text": text});
        if html {
            params["parse_mode"] = json!("HTML");
        }
        if can_stop {
            params["can_stop"] = json!(true);
        }
        let _: Value = self.call("sendMessageDraft", params, STALL_SECONDS).await?;
        Ok(())
    }

    pub async fn answer_callback_query(&self, id: &str, text: Option<&str>) -> Result<(), ApiError> {
        let mut params = json!({"callback_query_id": id});
        if let Some(t) = text.filter(|t| !t.is_empty()) {
            params["text"] = json!(t.chars().take(200).collect::<String>());
        }
        let _: Value = self.call("answerCallbackQuery", params, STALL_SECONDS).await?;
        Ok(())
    }

    /// Put a keyboard on a message already sent, or take it off with `[]`.
    pub async fn set_reply_markup(&self, chat_id: &str, message_id: i64, buttons: &[Button]) -> Result<(), ApiError> {
        let mut params = json!({"chat_id": chat_id, "message_id": message_id});
        if !buttons.is_empty() {
            params["reply_markup"] = json!({"inline_keyboard": keyboard(buttons)});
        }
        let _: Value = self.call("editMessageReplyMarkup", params, STALL_SECONDS).await?;
        Ok(())
    }

    pub async fn edit_message_text(&self, chat_id: &str, message_id: i64, text: &str, html: bool) -> Result<(), ApiError> {
        let mut params = json!({"chat_id": chat_id, "message_id": message_id, "text": text});
        if html {
            params["parse_mode"] = json!("HTML");
        }
        let _: Value = self.call("editMessageText", params, STALL_SECONDS).await?;
        Ok(())
    }

    pub async fn delete_message(&self, chat_id: &str, message_id: i64) -> Result<(), ApiError> {
        let _: Value = self.call("deleteMessage", json!({"chat_id": chat_id, "message_id": message_id}), STALL_SECONDS).await?;
        Ok(())
    }

    pub async fn set_my_commands(&self, commands: &[(&str, &str)]) -> Result<(), ApiError> {
        let list: Vec<Value> = commands.iter().map(|(c, d)| json!({"command": c, "description": d})).collect();
        let _: Value = self.call("setMyCommands", json!({"commands": list}), STALL_SECONDS).await?;
        Ok(())
    }

    /// Point the bot's menu button at the Mini App, or put the default back.
    pub async fn set_menu_button(&self, web_app: Option<&str>) -> Result<(), ApiError> {
        let button = match web_app {
            Some(url) => json!({"type": "web_app", "text": "Seahelm", "web_app": {"url": url}}),
            None => json!({"type": "default"}),
        };
        let _: Value = self.call("setChatMenuButton", json!({"menu_button": button}), STALL_SECONDS).await?;
        Ok(())
    }

    pub async fn get_file(&self, file_id: &str) -> Result<File, ApiError> {
        self.call("getFile", json!({"file_id": file_id}), STALL_SECONDS).await
    }

    /// The bytes at a `getFile` path, at most `MAX_FILE_BYTES`.
    pub async fn download_file(&self, file_path: &str) -> Result<Vec<u8>, ApiError> {
        // Telegram's paths are relative (`photos/file_0.jpg`); refuse anything
        // that could leave the file host's prefix.
        if file_path.starts_with('/') || file_path.contains("..") || file_path.contains("://") {
            return Err(ApiError::BadResponse);
        }
        let url = format!("{}/file/bot{}/{file_path}", self.base, self.token);
        let mut response = self
            .http
            .get(url)
            .timeout(Duration::from_secs(STALL_SECONDS * 4))
            .send()
            .await
            .map_err(|e| ApiError::Network(self.scrub(&describe(e))))?;
        // A stale path answers with a JSON error, not bytes.
        if response.status() != reqwest::StatusCode::OK {
            return Err(ApiError::BadResponse);
        }
        let mut data = Vec::new();
        while let Some(piece) = response.chunk().await.map_err(|e| ApiError::Network(self.scrub(&describe(e))))? {
            if data.len() + piece.len() > MAX_FILE_BYTES {
                return Err(ApiError::Network(format!("file exceeds {MAX_FILE_BYTES} bytes")));
            }
            data.extend_from_slice(&piece);
        }
        if data.is_empty() {
            return Err(ApiError::BadResponse);
        }
        Ok(data)
    }
}

/// A reqwest error in words, without the URL (which carries the token).
fn describe(e: reqwest::Error) -> String {
    if e.is_timeout() {
        return "no response in time".into();
    }
    e.without_url().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One request to a local stand-in for the Bot API: the raw request, and
    /// a `sendDocument`-shaped reply.
    async fn one_request(listener: tokio::net::TcpListener) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (mut s, _) = listener.accept().await.unwrap();
        let mut raw = Vec::new();
        let mut buf = [0u8; 8192];
        loop {
            let n = s.read(&mut buf).await.unwrap();
            raw.extend_from_slice(&buf[..n]);
            let text = String::from_utf8_lossy(&raw).to_string();
            if let Some((head, body)) = text.split_once("\r\n\r\n") {
                let len = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap()));
                if len.is_some_and(|l| body.len() >= l) || n == 0 {
                    break;
                }
            }
        }
        let reply = r#"{"ok":true,"result":{"message_id":7,"date":0,"chat":{"id":42,"type":"private"}}}"#;
        let out = format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}", reply.len());
        s.write_all(out.as_bytes()).await.unwrap();
        String::from_utf8_lossy(&raw).into_owned()
    }

    #[tokio::test]
    async fn uploads_a_file_as_a_multipart_form() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(one_request(listener));
        let bot = Bot::with_base(http_client(), "T0K", base);
        let id = bot.send_file("42", "notes.txt", b"hello file".to_vec(), Some("see this"), false).await.unwrap();
        let raw = server.await.unwrap();
        assert_eq!(id, 7);
        assert!(raw.starts_with("POST /botT0K/sendDocument "), "{raw}");
        assert!(raw.contains("multipart/form-data; boundary="));
        assert!(raw.contains("name=\"chat_id\"\r\n\r\n42"));
        assert!(raw.contains("name=\"document\"; filename=\"notes.txt\""));
        assert!(raw.contains("hello file"));
        assert!(raw.contains("name=\"caption\"\r\n\r\nsee this"));
    }

    #[tokio::test]
    async fn a_photo_goes_to_send_photo_without_an_empty_caption() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(one_request(listener));
        Bot::with_base(http_client(), "T", base).send_file("42", "a.png", vec![1, 2, 3], Some(""), true).await.unwrap();
        let raw = server.await.unwrap();
        assert!(raw.starts_with("POST /botT/sendPhoto "));
        assert!(raw.contains("name=\"photo\"; filename=\"a.png\""));
        assert!(!raw.contains("name=\"caption\""));
    }

    #[test]
    fn decodes_updates_leniently() {
        let raw = vec![
            json!({"update_id": 1, "message": {"message_id": 5, "date": 100, "chat": {"id": 7, "type": "private"}, "from": {"id": 7, "username": "me"}, "text": "hi"}}),
            json!({"update_id": 2, "message": {"message_id": "not a number"}}),
            json!({"update_id": 3, "stopped_message_generation": {"chat": {"id": 7, "type": "private"}, "draft_id": "62"}}),
            json!({"no_id": true}),
        ];
        let ups = decode_updates(raw);
        assert_eq!(ups.len(), 3);
        assert_eq!(ups[0].payload().unwrap().body(), Some("hi"));
        assert_eq!(ups[1].update_id, 2);
        assert!(ups[1].payload().is_none());
        assert_eq!(ups[2].stopped_message_generation.as_ref().unwrap().draft_id, 62);
    }

    #[test]
    fn classifies_errors() {
        let e = |code, d: &str| ApiError::Api { code, description: d.into() };
        assert!(e(401, "Unauthorized").is_fatal());
        assert!(!e(409, "Conflict").is_fatal());
        assert!(e(403, "bot was blocked by the user").is_chat_gone());
        assert!(e(400, "Bad Request: chat not found").is_chat_gone());
        assert!(!e(400, "Bad Request: can't parse entities").is_chat_gone());
        assert!(e(400, "Bad Request: message is not modified").is_not_modified());
    }

    #[test]
    fn keyboard_is_one_button_per_row() {
        let k = keyboard(&[Button::callback("Yes\nplease", "a"), Button::callback("No", "b")]);
        assert_eq!(k, json!([[{"text": "Yes please", "callback_data": "a"}], [{"text": "No", "callback_data": "b"}]]));
    }

    #[test]
    fn a_web_app_button_opens_its_url() {
        let k = keyboard(&[Button::web_app("Open page", "https://tg.x/?card=c-1"), Button::callback("A", "t")]);
        assert_eq!(k, json!([[{"text": "Open page", "web_app": {"url": "https://tg.x/?card=c-1"}}], [{"text": "A", "callback_data": "t"}]]));
    }

    #[test]
    fn names_people() {
        let u = User { id: 5, is_bot: None, first_name: Some("Ann".into()), username: None };
        assert_eq!(u.display_name(), "Ann");
        assert_eq!(u.via(), "telegram:5");
        let u = User { username: Some("ann".into()), ..u };
        assert_eq!(u.display_name(), "@ann");
        assert_eq!(u.via(), "telegram:@ann");
    }
}
