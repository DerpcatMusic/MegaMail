# Design System: MegaMail (Adobe Spectrum 2 Atomic UI)

MegaMail implements an **Adobe Spectrum 2** atomic UI design system on top of **GPUI Kit v1.1** (`apps/megamail/src/ui/`). Views consume semantic tokens and atomic primitives exclusively — raw `hsla(` / `rgb(` literals are banned in `apps/megamail/src/views/` and enforced by a unit test in `ui/atoms.rs`.

## Module Map

| File | Responsibility |
| --- | --- |
| `apps/megamail/src/ui/mod.rs` | Module declarations and re-exports (`tokens::*`, `atoms::*`) |
| `apps/megamail/src/ui/tokens.rs` | `S2Tokens`, `ThemeMode`, `SurfaceLayer`, `Attention`, `ButtonTone`, spacing, radii, typography, `sync_gpui_theme` |
| `apps/megamail/src/ui/icons.rs` | `icon(name, size_px, color)` and semantic mail-action helpers mapped to verified `gpui_kit::component::IconName` variants |
| `apps/megamail/src/ui/motion.rs` | `FAST_MS` (120), `NORMAL_MS` (180), `DELIBERATE_MS` (280), `reduced_motion`, `duration` |
| `apps/megamail/src/ui/atoms.rs` | Surface, hairline, button, nav, split tab, avatar, trust badge, status dot, kbd hint, section header, empty state, undo toast + contrast/source-lint tests |

## Color Ladder & 4-Tier Layering

The neutral gray ladder (`gray_25`..`gray_900`) flips cleanly between Light and Dark modes. `gray_25 / 50 / 75` are reserved for surface layers, `gray_100 / 200 / 300` for control fills and hairlines, and `gray_800 / 900` for high-contrast text, active borders, and neutral selected emphasis.

| Layer | Light | Dark | Usage |
| --- | --- | --- | --- |
| `Base` | `gray_75` (`#F3F3F3`) | `gray_25` (`#111111`) | Pasteboard / backing |
| `Layer1` | `gray_50` (`#F8F8F8`) | `gray_50` (`#1D1D1D`) | Side navigation rail & chrome |
| `Layer2` | `gray_25` (`#FFFFFF`) | `gray_75` (`#242424`) | Primary inbox list & reader canvas |
| `Elevated` | `gray_25` + S2 shadow | `gray_75` + S2 shadow | Popovers, command palette, modals, undo toasts |

### Attention Hierarchy (Rule of One)

- Neutral fills (`gray_100` / `selected_bg`, `gray_800` indicator bar/primary buttons) carry everyday navigation, tabs, and selection.
- Semantic **Spectrum Blue** `accent` (`#1473E6` light with `#FFFFFF` `on_accent`; `#4F92FF` dark with `#0D1117` `on_accent`) is reserved strictly for high-attention CTAs (Compose/Send) and unread signal dots.
- All primary, secondary, and muted text roles meet WCAG AA (`>= 4.5:1`) on every layer in both modes, verified by `ui::atoms::tests::text_contrast_meets_wcag_aa_on_all_layers`.

## Typography (4 Weights Only)

Allowed weights: `Regular` (`400`), `Medium` (`500`), `Bold` (`700`), `ExtraBold` (`800`). Never use Light or Thin.

| Token | Size | Weight | Role |
| --- | --- | --- | --- |
| `TYPE_HEADING` | `20px` | Bold (`700`) | Reader subject / page headings |
| `TYPE_TITLE_M` | `15px` | Bold (`700`) | Empty states / section titles |
| `TYPE_TITLE_S` | `13px` | Medium / Bold | Navigation items, row sender & subject |
| `TYPE_BODY` | `13.5px` | Regular (`400`) | Message body copy |
| `TYPE_BODY_S` | `12px` | Regular (`400`) | Row snippets, buttons, toast text |
| `TYPE_DETAIL` | `11px` | Medium (`500`) | Timestamps, counts, badges, kbd hints |

## Spacing, Shape & Elevation

- **Spacing:** `SP_2` (`2`), `SP_4` (`4`), `SP_6` (`6`), `SP_8` (`8`), `SP_12` (`12`), `SP_16` (`16`), `SP_24` (`24`), `SP_32` (`32`).
- **Radii:** `RADIUS_SM` (`4`), `RADIUS_MD` (`8`), `RADIUS_CONTAINER` (`12`), `RADIUS_CARD` (`16`), `RADIUS_PILL` (`9999`), plus concentric `nested_radius(outer, gap) -> Pixels`.
- **Borders:** `1px` hairlines only where needed; `2px` reserved for focus/active emphasis (e.g., selected `split_tab` bar).
- **Shadows:** Strictly limited to `SurfaceLayer::Elevated` via `S2Tokens::shadow_elevated()`.
- **Icons:** Verified outline icons from `gpui_kit::component::IconName` rendered via `ui::icons::icon`.

## Atomic Primitives

`surface`, `container_card`, `hairline_h`, `hairline_v`, `action_btn`, `nav_item`, `split_tab`, `sender_avatar`, `trust_badge`, `status_dot`, `kbd_hint`, `section_header`, `empty_state`, and `undo_toast`.

## Motion

`FAST_MS` (`120ms`), `NORMAL_MS` (`180ms`), and `DELIBERATE_MS` (`280ms`). Always route durations through `ui::motion::duration(ms, cx)` so system/app reduced-motion preferences (`cx.reduce_motion()`) resolve to `Duration::ZERO`.
