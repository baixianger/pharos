//! Terminal images sourced from bundled provider assets or already-authorized bytes.
//! Initialize the terminal query once before starting the event loop; never parse paths or URLs.
use ratatui::{Frame, layout::Rect};
use ratatui_image::{
    Resize, StatefulImage,
    picker::{Picker, ProtocolType, cap_parser::QueryStdioOptions},
    protocol::StatefulProtocol,
};
use std::{
    collections::HashMap,
    io::{Cursor, IsTerminal},
    time::Duration,
};

const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_EDGE: u32 = 4096;
const MAX_PIXELS: u64 = 16_000_000;
const MAX_PLACEMENTS: usize = 128;
/// How long the terminal capability query may block the first frame.
///
/// The upstream default is two seconds, which only pays off for a terminal that
/// never answers it (a PTY driven by a script, tmux without passthrough). The
/// query runs once, before the event loop reads stdin, so its timeout is added
/// to every cold start; real terminals answer in a few milliseconds.
const DEFAULT_QUERY_TIMEOUT_MS: u64 = 250;
const MIN_QUERY_TIMEOUT_MS: u64 = 50;
const MAX_QUERY_TIMEOUT_MS: u64 = 2_000;

fn query_timeout_from(value: Option<&str>) -> Duration {
    value
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .map(|ms| Duration::from_millis(ms.clamp(MIN_QUERY_TIMEOUT_MS, MAX_QUERY_TIMEOUT_MS)))
        .unwrap_or(Duration::from_millis(DEFAULT_QUERY_TIMEOUT_MS))
}

fn query_timeout() -> Duration {
    query_timeout_from(std::env::var("PHAROS_TUI_IMAGE_QUERY_MS").ok().as_deref())
}

#[derive(Clone, Copy, Hash, Eq, PartialEq)]
pub(crate) enum Provider {
    Codex,
    Claude,
    Dsh,
    Antigravity,
}
impl Provider {
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "codex" => Some(Self::Codex),
            "claude" | "claude code" | "claude-code" | "claudecode" => Some(Self::Claude),
            "dsh" | "deepseek" => Some(Self::Dsh),
            "agy" | "antigravity" => Some(Self::Antigravity),
            _ => None,
        }
    }
    pub(crate) fn fallback(self) -> &'static str {
        match self {
            Self::Codex => "CX",
            Self::Claude => "CL",
            Self::Dsh => "DS",
            Self::Antigravity => "AG",
        }
    }
    fn png(self) -> &'static [u8] {
        match self {
            Self::Codex => include_bytes!("../assets/providers/codex-color.png"),
            Self::Claude => include_bytes!("../assets/providers/claude-color.png"),
            Self::Dsh => include_bytes!("../assets/providers/deepseek-color.png"),
            Self::Antigravity => include_bytes!("../assets/providers/antigravity-color.png"),
        }
    }
}

/// A terminal query may return half-block fallback; that is deliberately treated as unsupported.
/// Callers display their normal name/initial when `None` or when loading fails.
pub(crate) struct TerminalImages {
    picker: Picker,
    providers: HashMap<(Provider, String), StatefulProtocol>,
}
impl TerminalImages {
    /// Portable in-buffer image drawing. Unlike terminal image protocols, these
    /// cells are ordinary Ratatui content and scroll/clear with the frame.
    /// A terminal with no color support should retain its textual fallback.
    pub(crate) fn buffered() -> Self {
        Self {
            picker: Picker::halfblocks(),
            providers: HashMap::new(),
        }
    }

    pub(crate) fn detect() -> Option<Self> {
        if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
            return None;
        }
        let picker = Picker::from_query_stdio_with_options(QueryStdioOptions {
            timeout: query_timeout(),
            ..Default::default()
        })
        .ok()?;
        if matches!(picker.protocol_type(), ProtocolType::Halfblocks) {
            return None;
        }
        Some(Self {
            picker,
            providers: HashMap::new(),
        })
    }
    pub(crate) fn supports_native(&self) -> bool {
        !matches!(self.picker.protocol_type(), ProtocolType::Halfblocks)
    }
    pub(crate) fn provider(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        provider: Provider,
        placement: &str,
    ) -> bool {
        if area.is_empty() || !self.supports_native() {
            return false;
        }
        let key = (provider, placement.to_owned());
        if !self.providers.contains_key(&key) {
            if self.providers.len() >= MAX_PLACEMENTS {
                return false;
            }
            let Some(image) = self.load_logo(provider.png()) else {
                return false;
            };
            self.providers.insert(key.clone(), image);
        }
        let state = self.providers.get_mut(&key).expect("inserted above");
        frame.render_stateful_widget(StatefulImage::new().resize(Resize::Fit(None)), area, state);
        true
    }
    fn load_logo(&self, bytes: &[u8]) -> Option<StatefulProtocol> {
        let image = image::load_from_memory(bytes).ok()?.thumbnail(64, 64);
        Some(self.picker.new_resize_protocol(image))
    }
    /// Only call with bytes that the application has already authorized; never fetch a URL here.
    pub(crate) fn load(&self, bytes: &[u8]) -> Option<StatefulProtocol> {
        if bytes.is_empty() || bytes.len() > MAX_BYTES {
            return None;
        }
        let reader = image::ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .ok()?;
        let (w, h) = reader.into_dimensions().ok()?;
        if w == 0
            || h == 0
            || w > MAX_EDGE
            || h > MAX_EDGE
            || u64::from(w) * u64::from(h) > MAX_PIXELS
        {
            return None;
        }
        let image = image::load_from_memory(bytes).ok()?;
        Some(self.picker.new_resize_protocol(image))
    }
    pub(crate) fn render(frame: &mut Frame<'_>, area: Rect, image: &mut StatefulProtocol) {
        if !area.is_empty() {
            frame.render_stateful_widget(
                StatefulImage::new().resize(Resize::Fit(None)),
                area,
                image,
            );
        }
    }

    /// Drop image states on tab/viewport changes. The caller must force a complete
    /// terminal redraw; protocol-specific image removal is not guaranteed by this.
    /// With `buffered`, normal Ratatui frame clearing removes the cells.
    pub(crate) fn invalidate(&mut self) {
        self.providers.clear();
    }

    /// A generic silhouette, not a representation of an actual person.
    pub(crate) fn default_avatar(&self) -> StatefulProtocol {
        let mut pixels = image::RgbaImage::from_pixel(16, 16, image::Rgba([0, 0, 0, 0]));
        for y in 2_i32..15 {
            for x in 2_i32..14 {
                let head = (x - 8).pow(2) + (y - 5).pow(2) <= 9;
                let body = y >= 10 && (x - 8).abs() <= 5 && (x - 8).pow(2) + (y - 15).pow(2) <= 36;
                if head || body {
                    pixels.put_pixel(x as u32, y as u32, image::Rgba([130, 150, 178, 255]));
                }
            }
        }
        self.picker
            .new_resize_protocol(image::DynamicImage::ImageRgba8(pixels))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bundled_assets_decode_and_untrusted_inputs_are_bounded() {
        let images = TerminalImages {
            picker: Picker::halfblocks(),
            providers: HashMap::new(),
        };
        for p in [
            Provider::Codex,
            Provider::Claude,
            Provider::Dsh,
            Provider::Antigravity,
        ] {
            assert!(images.load(p.png()).is_some());
        }
        assert!(images.load(&[]).is_none());
        assert!(images.load(b"not an image").is_none());
        assert!(images.load(&vec![0; MAX_BYTES + 1]).is_none());
        assert!(Provider::from_name("Claude Code").is_some());
        assert!(Provider::from_name("claude-code").is_some());
        assert!(Provider::from_name("claudecode").is_some());
        assert!(Provider::from_name("Gemini").is_none());
    }

    #[test]
    fn halfblocks_skip_small_provider_images() {
        use ratatui::{Terminal, backend::TestBackend};
        let mut terminal = Terminal::new(TestBackend::new(8, 3)).unwrap();
        let mut images = TerminalImages::buffered();
        assert!(!images.supports_native());
        terminal.draw(|frame| assert!(!images.provider(frame, Rect::new(0, 0, 2, 1), Provider::Claude, "row-1"))).unwrap();
        assert!(terminal.backend().buffer().content.iter().all(|cell| cell.symbol() == " "));
    }

    #[test]
    fn terminal_query_timeout_is_bounded_and_overridable() {
        let default = Duration::from_millis(DEFAULT_QUERY_TIMEOUT_MS);
        assert_eq!(query_timeout_from(None), default);
        assert_eq!(query_timeout_from(Some("bogus")), default);
        assert_eq!(query_timeout_from(Some("120")), Duration::from_millis(120));
        assert_eq!(query_timeout_from(Some(" 120 ")), Duration::from_millis(120));
        assert_eq!(
            query_timeout_from(Some("1")),
            Duration::from_millis(MIN_QUERY_TIMEOUT_MS)
        );
        assert_eq!(
            query_timeout_from(Some("99999")),
            Duration::from_millis(MAX_QUERY_TIMEOUT_MS)
        );
    }
}
