# airsplice-ui

What the Airsplice apps' windows have in common, so that they look and
behave as one family and a fix is made once. It is built on
[GPUI](https://www.gpui.rs), as the apps are.

| Module | What |
|---|---|
| `theme` | `Theme`, the dark palette, and `mono_font()`, the monospace face for the platform |
| `icons` | `Icon`, the stroke icons the apps share, and `Assets`, which serves them to GPUI's `svg()` element. `icon_set!` and `svg()` make a set of an app's own in the same style |
| `widgets` | `icon`, `icon_button`, `button`, `pill`, `field`, `caret`, `checkbox`, `heading`, `mono`, `one_line`, `slider`, `bounds_probe` |
| `screen` | `cover_when_open`, which makes an output's window cover its whole screen on macOS, menu bar included |

## Using it

```rust
use airsplice_ui::icons::{Assets, Icon};
use airsplice_ui::theme::Theme;
use airsplice_ui::widgets::{Tone, button};

Application::new().with_assets(Assets).run(|cx| { /* ... */ });

button("save", "Save", Some(Icon::Check), Tone::Primary, true)
```

An app that patches GPUI (`[patch.crates-io]` in its own manifest) gets
this crate built against the same patched copy: there is one GPUI in an
app, whichever it is.

## What stays in each app

The views themselves, and the title and status bars: they differ from app
to app in what they hold. Airsplice Graphics draws its controls with
gpui-component and keeps its own icon set, made with `icon_set!`, and
its own `install`, which gives gpui-component's controls this palette.
