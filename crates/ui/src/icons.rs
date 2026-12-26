//! Embedded stroke icons, served to GPUI's `svg()` element as assets: one
//! style (a 24-unit square, 2-unit round strokes, white, tinted where it
//! is drawn) for every Airsplice app.

use std::borrow::Cow;

use anyhow::Result;
use gpui::{AssetSource, SharedString};

/// Make an icon set: an enum of icons, each with the name of its file and
/// the drawing inside its `<svg>` element. [`Icon`] is made with it, and
/// an app with icons of its own makes its set the same way.
#[macro_export]
macro_rules! icon_set {
    ($(#[$meta:meta])* $vis:vis enum $set:ident { $($name:ident => $file:literal, $body:literal;)* }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        $vis enum $set {
            $($name,)*
        }

        impl $set {
            pub const ALL: &[$set] = &[$($set::$name,)*];

            /// The name of the icon's file, without `.svg`.
            pub fn file(self) -> &'static str {
                match self {
                    $($set::$name => $file,)*
                }
            }

            /// What is drawn, to go inside the frame `icons::svg` gives.
            pub fn body(self) -> &'static str {
                match self {
                    $($set::$name => $body,)*
                }
            }
        }
    };
}

icon_set! {
    /// An icon the apps share, by what it shows.
    pub enum Icon {
        Play => "play", r##"<path d="M7 4.5v15l12-7.5z" fill="#fff" stroke-linejoin="round"/>"##;
        Pause => "pause", r##"<rect x="6" y="4.5" width="4" height="15" rx="1" fill="#fff"/><rect x="14" y="4.5" width="4" height="15" rx="1" fill="#fff"/>"##;
        SkipBack => "skip-back", r##"<path d="M18 5v14L8 12z" fill="#fff"/><path d="M6 5v14"/>"##;
        SkipForward => "skip-forward", r##"<path d="M6 5v14l10-7z" fill="#fff"/><path d="M18 5v14"/>"##;
        Repeat => "repeat", r##"<path d="M17 2l4 4-4 4"/><path d="M3 11v-1a4 4 0 0 1 4-4h14"/><path d="M7 22l-4-4 4-4"/><path d="M21 13v1a4 4 0 0 1-4 4H3"/>"##;
        RepeatOne => "repeat-one", r##"<path d="M17 2l4 4-4 4"/><path d="M3 11v-1a4 4 0 0 1 4-4h14"/><path d="M7 22l-4-4 4-4"/><path d="M21 13v1a4 4 0 0 1-4 4H3"/><path d="M11 10l1.5-1v6"/>"##;
        Volume => "volume", r##"<path d="M11 5L6 9H2v6h4l5 4z" fill="#fff"/><path d="M15.5 8.5a5 5 0 0 1 0 7"/><path d="M19 5a10 10 0 0 1 0 14"/>"##;
        VolumeMuted => "volume-muted", r##"<path d="M11 5L6 9H2v6h4l5 4z" fill="#fff"/><path d="M22 9l-6 6"/><path d="M16 9l6 6"/>"##;
        Plus => "plus", r##"<path d="M12 5v14M5 12h14"/>"##;
        Close => "close", r##"<path d="M6 6l12 12M18 6L6 18"/>"##;
        Music => "music", r##"<path d="M9 18V5l12-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="18" cy="16" r="3"/>"##;
        Film => "film", r##"<rect x="3" y="3" width="18" height="18" rx="2"/><path d="M7 3v18M17 3v18M3 12h18M3 7.5h4M3 16.5h4M17 7.5h4M17 16.5h4"/>"##;
        PanelLeft => "panel-left", r##"<rect x="3" y="3" width="18" height="18" rx="2"/><path d="M9 3v18"/>"##;
        PanelRight => "panel-right", r##"<rect x="3" y="3" width="18" height="18" rx="2"/><path d="M15 3v18"/>"##;
        Info => "info", r##"<circle cx="12" cy="12" r="9"/><path d="M12 16v-5M12 8h.01"/>"##;
        Search => "search", r##"<circle cx="11" cy="11" r="7"/><path d="M21 21l-4.3-4.3"/>"##;
        ChevronRight => "chevron-right", r##"<path d="M9 6l6 6-6 6"/>"##;
        ChevronDown => "chevron-down", r##"<path d="M6 9l6 6 6-6"/>"##;
        FolderOpen => "folder-open", r##"<path d="M3 17.5V6.5A1.5 1.5 0 0 1 4.5 5h4.6l2 2h7.4A1.5 1.5 0 0 1 20 8.5V10"/><path d="M3.3 18.4l2.4-6.7A1.5 1.5 0 0 1 7.1 10.7h13.3a1 1 0 0 1 .95 1.3l-2.1 6a1.5 1.5 0 0 1-1.4 1H4.5a1.2 1.2 0 0 1-1.2-.6z"/>"##;
        Folder => "folder", r##"<path d="M3 6.5A1.5 1.5 0 0 1 4.5 5h4.6l2 2h8.4A1.5 1.5 0 0 1 21 8.5v9a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 17.5z"/>"##;
        Display => "display", r##"<rect x="2.5" y="4" width="19" height="13" rx="2"/><path d="M8 21h8M12 17v4"/>"##;
        Check => "check", r##"<path d="M5 12.5l4.5 4.5L19 7"/>"##;
        Minus => "minus", r##"<path d="M5 12h14"/>"##;
        Warning => "warning", r##"<path d="M12 3.5L2.5 20h19z"/><path d="M12 10v4.5M12 17.5h.01"/>"##;
        // Two shots side by side, and two overlapping with the second
        // half see-through.
        Cut => "cut", r##"<rect x="2.5" y="6" width="8" height="12" rx="1.5"/><rect x="13.5" y="6" width="8" height="12" rx="1.5"/>"##;
        Dissolve => "dissolve", r##"<rect x="2.5" y="6" width="12" height="12" rx="1.5"/><rect x="9.5" y="6" width="12" height="12" rx="1.5" fill="#fff" fill-opacity=".4"/>"##;
        // A signal going out both ways.
        Remote => "remote", r##"<circle cx="12" cy="12" r="2" fill="#fff"/><path d="M8.5 8.5a5 5 0 0 0 0 7M15.5 8.5a5 5 0 0 1 0 7M5.6 5.6a9 9 0 0 0 0 12.8M18.4 5.6a9 9 0 0 1 0 12.8"/>"##;
        Settings => "settings", r##"<circle cx="12" cy="12" r="3"/><circle cx="12" cy="12" r="6.5"/><path d="M12 2.5v3M12 18.5v3M2.5 12h3M18.5 12h3M5.3 5.3l2.1 2.1M16.6 16.6l2.1 2.1M5.3 18.7l2.1-2.1M16.6 7.4l2.1-2.1"/>"##;
        Stop => "stop", r##"<rect x="6" y="6" width="12" height="12" rx="1.5" fill="#fff"/>"##;
        Record => "record", r##"<circle cx="12" cy="12" r="6.5" fill="#fff"/>"##;
        // A lamp and its beam.
        Bulb => "bulb", r##"<path d="M9 3h6l-1 6h-4z"/><path d="M10 9l-5 12h14l-5-12"/>"##;
        Grid => "grid", r##"<rect x="3.5" y="3.5" width="7" height="7" rx="1"/><rect x="13.5" y="3.5" width="7" height="7" rx="1"/><rect x="3.5" y="13.5" width="7" height="7" rx="1"/><rect x="13.5" y="13.5" width="7" height="7" rx="1"/>"##;
        Sliders => "sliders", r##"<path d="M6 4v16M12 4v16M18 4v16"/><path d="M4 15h4M10 8h4M16 13h4"/>"##;
        Trash => "trash", r##"<path d="M4 7h16M10 7V4.5h4V7M6.5 7l1 13h9l1-13"/>"##;
        // Four ways to drag.
        Move => "move", r##"<path d="M12 3v18M3 12h18M9 6l3-3 3 3M9 18l3 3 3-3M6 9l-3 3 3 3M18 9l3 3-3 3"/>"##;
        // Two arrows chasing each other round.
        Refresh => "refresh", r##"<path d="M20 11a8 8 0 0 0-14.5-4.5L4 8"/><path d="M4 3.5V8h4.5"/><path d="M4 13a8 8 0 0 0 14.5 4.5L20 16"/><path d="M20 20.5V16h-4.5"/>"##;
        Speaker => "speaker", r##"<path d="M4 9.5h3.5L12 5.5v13l-4.5-4H4z"/><path d="M15.5 9a4 4 0 0 1 0 6M18 6.5a7.5 7.5 0 0 1 0 11"/>"##;
    }
}

impl Icon {
    /// Where GPUI's `svg()` element finds the icon, served by [`Assets`].
    pub fn path(self) -> SharedString {
        format!("icons/{}.svg", self.file()).into()
    }
}

/// A whole icon file around `body`: the square, the stroke and its round
/// ends that every icon is drawn with.
pub fn svg(body: &str) -> Vec<u8> {
    format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">{body}</svg>"##).into_bytes()
}

/// The icons as GPUI assets: give it to `Application::with_assets`.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let Some(icon) = Icon::ALL.iter().find(|i| i.path().as_ref() == path) else {
            return Ok(None);
        };
        Ok(Some(Cow::Owned(svg(icon.body()))))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(Icon::ALL.iter().map(|i| i.path()).filter(|p| p.starts_with(path)).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_parses_with_the_renderer_gpui_uses() {
        for &icon in Icon::ALL {
            let data = Assets.load(&icon.path()).unwrap().expect("icon served");
            let tree = usvg::Tree::from_data(&data, &usvg::Options::default());
            assert!(tree.is_ok(), "{icon:?}: {:?}", tree.err());
            assert!(tree.unwrap().root().has_children(), "{icon:?} is empty");
        }
        assert!(Assets.load("icons/missing.svg").unwrap().is_none());
    }

    #[test]
    fn no_two_icons_share_a_file() {
        let mut files: Vec<_> = Icon::ALL.iter().map(|i| i.file()).collect();
        files.sort_unstable();
        files.dedup();
        assert_eq!(files.len(), Icon::ALL.len());
    }
}
