//! Drawing a description's pictures from the window's [`MediaCache`]: the
//! rows of pictures, each picture's slot, and the words that stand in for
//! a picture that is not drawn.
//!
//! A slot that loads keeps the picture's reserved size (or
//! [`LOADING_HEIGHT`]) until it either draws the picture or ends in words;
//! words take the words-only look, at least [`WORDS_HEIGHT`], leading
//! aligned like the consent slot. A loaded picture is a tab stop: a click,
//! Return or Space opens it ([`open_picture`], the one place that decides,
//! for the viewer to replace).

use std::cell::RefCell;
use std::sync::Arc;

use gpui::prelude::FluentBuilder;
use gpui::{
    canvas, div, img, px, AnyElement, App, Entity, ImageSource, InteractiveElement, IntoElement,
    ParentElement, RenderImage, RenderOnce, SharedString, StatefulInteractiveElement, Styled,
    Window,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::Sizable;
use gpui_component::{h_flex, v_flex, ActiveTheme};
use prmarmot_core::reader::comment::{Block, Inline};
use prmarmot_core::reader::copy;
use prmarmot_core::reader::media::fetch::{Slot, SlotAction};
use prmarmot_core::reader::media::video::{Format, Video, MAX_VIDEO_BYTES};
use prmarmot_core::reader::media::{
    MediaKind, MediaOrigin, MediaRef, MAX_MEDIA_PER_BODY, MAX_MEDIA_PER_PAGE,
};

use super::{MediaCache, State, MAX_HEIGHT, MAX_WIDTH, WORDS_HEIGHT};

/// The column a tall picture must leave free for its words beside it.
pub const SIDE_TEXT_ROOM: f32 = 240.;

pub(super) enum Look {
    /// Not fetched: words decided from the address alone.
    Decided(Slot),
    Loading,
    Picture(Arc<RenderImage>),
    /// Fetched and shown as words.
    Ended(Slot),
}

/// The pictures and videos one page may draw, its description and comments
/// together: at most [`MAX_MEDIA_PER_PAGE`], by slot. The first drawn are
/// taken and stay taken for the visit, so an earlier page of comments that
/// comes in above never turns a picture already shown into words.
#[derive(Default)]
pub struct PageMedia(RefCell<std::collections::HashSet<String>>);

impl PageMedia {
    fn admit(&self, id: &str) -> bool {
        let mut taken = self.0.borrow_mut();
        taken.contains(id) || (taken.len() < MAX_MEDIA_PER_PAGE && taken.insert(id.to_owned()))
    }
}

/// What the drawing of a description and its comments needs for pictures.
#[derive(Clone)]
pub struct Pictures {
    pub cache: Entity<MediaCache>,
    pub provider: SharedString,
    pub scroll: gpui::ScrollHandle,
    #[cfg(target_os = "macos")]
    pub page_focus: gpui::FocusHandle,
    pub in_sheet: bool,
    pub rows: std::rc::Rc<super::anchor::Rows>,
    pub page: std::rc::Rc<PageMedia>,
}

struct Drawing {
    pictures: Pictures,
    /// The comment being drawn; `None` for the description.
    entry: Option<SharedString>,
    videos: usize,
    items: usize,
}

thread_local! {
    static PICTURES: RefCell<Option<Drawing>> = const { RefCell::new(None) };
}

#[cfg(all(test, feature = "shots"))]
thread_local! {
    /// Each drawn picture's focus, by its address, for the scenes.
    pub static SHOTS_FOCUS: RefCell<std::collections::HashMap<String, gpui::FocusHandle>> =
        RefCell::new(std::collections::HashMap::new());
}

/// Draw the description in `f` with pictures: its Markdown drawing reads
/// them from here, so the reader's comment drawing it shares never sees them.
pub fn with_pictures<R>(pictures: &Pictures, f: impl FnOnce() -> R) -> R {
    drawing(pictures, None, f)
}

/// [`with_pictures`] for the overview's comment or review summary `entry`.
pub fn with_entry_pictures<R>(pictures: &Pictures, entry: &str, f: impl FnOnce() -> R) -> R {
    drawing(pictures, Some(entry.to_owned().into()), f)
}

fn drawing<R>(pictures: &Pictures, entry: Option<SharedString>, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<Drawing>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let previous = self.0.take();
            PICTURES.with(|p| *p.borrow_mut() = previous);
        }
    }
    let drawing = Drawing {
        pictures: pictures.clone(),
        entry,
        videos: 0,
        items: 0,
    };
    let _restore = Restore(PICTURES.with(|p| p.replace(Some(drawing))));
    f()
}

/// One image of a block of images.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub alt: String,
    /// Its checked address; `None` when core refused it.
    pub src: Option<MediaRef>,
    /// Where the author's link around it goes, when it has one.
    pub link: Option<String>,
}

/// The images of a block that holds only images (each alone or inside a
/// link of its own, with the spaces and breaks between them); `None` for
/// anything else.
pub fn image_items(block: &Block) -> Option<Vec<Item>> {
    let inlines = match block {
        Block::Paragraph(inlines) => inlines,
        Block::Media {
            media,
            kind: MediaKind::Image,
            ..
        } => {
            return Some(vec![Item {
                alt: media.alt.clone(),
                src: Some(media.clone()),
                link: None,
            }])
        }
        _ => return None,
    };
    let mut items = Vec::new();
    for inline in inlines {
        match inline {
            Inline::Image { alt, src } => items.push(Item {
                alt: alt.clone(),
                src: src.clone(),
                link: None,
            }),
            Inline::Link { label, url } => {
                let mut images = label.iter().filter(|inline| !blank(inline));
                match (images.next(), images.next()) {
                    (Some(Inline::Image { alt, src }), None) => items.push(Item {
                        alt: alt.clone(),
                        src: src.clone(),
                        link: Some(url.clone()),
                    }),
                    _ => return None,
                }
            }
            inline if blank(inline) => {}
            _ => return None,
        }
    }
    (!items.is_empty()).then_some(items)
}

fn blank(inline: &Inline) -> bool {
    match inline {
        Inline::Break => true,
        Inline::Text(text) => text.trim().is_empty(),
        _ => false,
    }
}

/// The blocks as they are drawn, each with its index: while pictures are
/// drawn, the image blocks of one paragraph of the body (`joined`) are one
/// row; every other block is alone, so paragraphs stack.
pub fn runs(blocks: &[Block]) -> Vec<(usize, &[Block])> {
    rows(blocks, PICTURES.with(|p| p.borrow().is_some()))
}

fn rows(blocks: &[Block], active: bool) -> Vec<(usize, &[Block])> {
    let mut out = Vec::new();
    let mut n = 0;
    while n < blocks.len() {
        let mut end = n + 1;
        if active && image_items(&blocks[n]).is_some() {
            while end < blocks.len()
                && matches!(
                    blocks[end],
                    Block::Media {
                        kind: MediaKind::Image,
                        joined: true,
                        ..
                    }
                )
            {
                end += 1;
            }
        }
        out.push((n, &blocks[n..end]));
        n = end;
    }
    out
}

/// A row of pictures, when pictures are being drawn and every block of
/// `run` is only images; `None` otherwise. Pictures that fit side by side
/// sit side by side, 8 pt apart; the rest wrap in reading order, never
/// shrunk to make a pair.
pub fn picture_run(id: &str, run: &[Block], cx: &App) -> Option<AnyElement> {
    let pictures = PICTURES.with_borrow(|p| p.as_ref().map(|d| d.pictures.clone()))?;
    if let [Block::Media {
        media,
        kind: MediaKind::Video,
        ..
    }] = run
    {
        let row = video(id, media, &pictures, None, cx);
        return Some(upload_row(id, video_stage(&media.url, cx), row));
    }
    let mut items = Vec::new();
    for block in run {
        items.extend(image_items(block)?);
    }
    let alone = items.len() == 1;
    Some(
        h_flex()
            .w_full()
            .flex_wrap()
            .items_start()
            .gap(px(8.))
            .children(items.into_iter().enumerate().map(|(k, item)| {
                let id = format!("{id}-{k}");
                match &item.src {
                    Some(media) => slot(&id, &item, media, alone, &pictures, cx),
                    None => {
                        let text = copy::image_not_loaded(&item.alt);
                        words(&id, &text, Some(&text), None, None, cx)
                    }
                }
            }))
            .into_any_element(),
    )
}

/// Keep the authored link (including its formatting) unless we know it is a movie.
pub fn attachment(
    id: &str,
    media: &MediaRef,
    link: AnyElement,
    table: Option<(&str, &mut Option<AnyElement>)>,
    cx: &App,
) -> AnyElement {
    let pictures = PICTURES.with_borrow(|p| p.as_ref().map(|d| d.pictures.clone()));
    let Some(pictures) = pictures else {
        return link;
    };
    let standalone = table.is_none();
    let stage = video_stage(&media.url, cx);
    let row = if stage > 0 {
        video(id, media, &pictures, table, cx)
    } else if can_probe(id, media, &pictures) {
        div()
            .id(SharedString::from(format!("mdv-{id}")))
            .relative()
            .w_full()
            .child(UploadLink {
                id: format!("mdp-video-{id}").into(),
                url: media.url.clone(),
                label: if media.alt.is_empty() {
                    media.url.clone()
                } else {
                    media.alt.clone()
                },
                content: LinkContent::Authored(link),
            })
            .child(probe(id, &pictures, media, true))
            .into_any_element()
    } else {
        return link;
    };
    if standalone {
        upload_row(id, stage, row)
    } else {
        row
    }
}

pub fn upload_row(id: &str, stage: usize, child: AnyElement) -> AnyElement {
    measured(
        format!("upload-{id}"),
        super::anchor::Stage::Upload(stage),
        child,
    )
}

pub fn player_row(id: &str, playing: bool, child: AnyElement) -> AnyElement {
    measured(
        format!("player-{id}"),
        super::anchor::Stage::Player(playing),
        child,
    )
}

fn measured(id: String, stage: super::anchor::Stage, child: AnyElement) -> AnyElement {
    let Some(rows) = PICTURES.with_borrow(|p| p.as_ref().map(|d| d.pictures.rows.clone())) else {
        return child;
    };
    super::anchor::Row {
        id: id.into(),
        child,
        rows,
        stage,
    }
    .into_any_element()
}

/// Keep the same tab stop when the authored link becomes Open on GitHub.
#[derive(IntoElement)]
struct UploadLink {
    id: SharedString,
    url: String,
    label: String,
    content: LinkContent,
}

enum LinkContent {
    Authored(AnyElement),
    OpenVideo(String),
}

impl RenderOnce for UploadLink {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = window
            .use_keyed_state(self.id.clone(), cx, |_, cx| {
                cx.focus_handle().tab_stop(true)
            })
            .read(cx)
            .clone();
        #[cfg(all(test, feature = "shots"))]
        SHOTS_FOCUS.with_borrow_mut(|map| map.insert(format!("open:{}", self.url), focus.clone()));
        match self.content {
            LinkContent::Authored(link) => {
                let ring = focus.is_focused(window) && window.last_input_was_keyboard();
                div()
                    .id(self.id)
                    .role(gpui::Role::Link)
                    .aria_label(self.label)
                    .track_focus(&focus)
                    .when(ring, |d| d.bg(cx.theme().accent))
                    .on_click(move |event, _, cx| {
                        // InteractiveText handles pointer clicks on the link itself.
                        if matches!(event, gpui::ClickEvent::Keyboard(_)) {
                            crate::open::open_web_url(cx, &self.url);
                        }
                    })
                    .child(link)
                    .into_any_element()
            }
            LinkContent::OpenVideo(name) => Button::new(self.id)
                .link()
                .small()
                .role(gpui::Role::Link)
                .track_focus(&focus)
                .accessibility_label(format!("{}: {name}", self.label))
                .label(self.label)
                .on_click(move |_, _, cx| {
                    crate::open::open_web_url(cx, &self.url);
                })
                .into_any_element(),
        }
    }
}

fn can_probe(id: &str, media: &MediaRef, pictures: &Pictures) -> bool {
    pictures.provider.as_ref() == "GitHub"
        && media.origin.github_served()
        && media.url.starts_with("https://")
        && reserve_item(id)
}

// Lone links in table cells are inlines, so share the parser's media
// budget across cells, pictures and standalone uploads in reading order,
// then the page's.
fn reserve_item(id: &str) -> bool {
    PICTURES.with_borrow_mut(|p| {
        let drawing = p.as_mut().expect("drawing a description");
        drawing.items += 1;
        drawing.items <= MAX_MEDIA_PER_BODY && drawing.pictures.page.admit(id)
    })
}

/// An upload can turn into a video in two steps: GitHub's rendered body
/// identifies it first, then the probe adds the details and controls.
pub fn video_stage(url: &str, cx: &App) -> usize {
    PICTURES.with_borrow(|p| {
        p.as_ref().map_or(0, |drawing| {
            let cache = drawing.pictures.cache.read(cx);
            if matches!(cache.states.get(url), Some(State::Probed(Some(_)))) {
                2
            } else {
                usize::from(cache.rendered.is_video(url))
            }
        })
    })
}

pub(super) const LARGE: &str = "Too large to play here (100 MiB max)";
pub(super) const DISCLOSURE: &str =
    "Playing a video saves a temporary copy on this Mac, even for private uploads.";

#[derive(Debug, PartialEq)]
enum Offer {
    LinkOnly,
    Note(&'static str),
    Play(Video),
}

fn offer(video: Video, native: bool) -> Offer {
    if !native {
        Offer::LinkOnly
    } else if video.format == Format::WebM {
        Offer::Note("WebM can’t play here")
    } else if video.bytes.is_some_and(|n| n > MAX_VIDEO_BYTES) {
        Offer::Note(LARGE)
    } else {
        Offer::Play(video)
    }
}

fn video(
    id: &str,
    media: &MediaRef,
    pictures: &Pictures,
    table: Option<(&str, &mut Option<AnyElement>)>,
    cx: &App,
) -> AnyElement {
    let number = PICTURES.with_borrow_mut(|p| {
        let drawing = p.as_mut().expect("drawing a description");
        drawing.videos += 1;
        drawing.videos
    });
    let name = if media.alt.trim().is_empty() {
        format!("Video {number}")
    } else {
        media.alt.trim().to_owned()
    };
    let allowed = can_probe(id, media, pictures);
    let cache = pictures.cache.read(cx);
    let state = cache.states.get(&media.url);
    let details = match state {
        Some(State::Probed(Some(video))) => Some(copy::video_details(*video)),
        None | Some(State::Queued { .. } | State::Fetching { .. }) if allowed => {
            Some(copy::VIDEO_LOADING.to_owned())
        }
        _ => None,
    };
    let url = match &media.origin {
        MediaOrigin::GithubAttachment { uuid }
            if media.url.starts_with("https://private-user-images.") =>
        {
            format!("https://github.com/user-attachments/assets/{uuid}")
        }
        _ => media.url.clone(),
    };
    let label = copy::open_on(&pictures.provider);
    let spoken = match &table {
        Some((column, _)) if !column.is_empty() => format!("{column}, {name}"),
        _ => name.clone(),
    };
    let action = match state {
        Some(State::Probed(Some(video))) if allowed => offer(*video, cfg!(target_os = "macos")),
        _ => Offer::LinkOnly,
    };
    let (stage, note) = match action {
        Offer::Note(text) => (None, Some(text)),
        #[cfg(target_os = "macos")]
        Offer::Play(video) => {
            let button = super::player::play(
                super::player::Clip {
                    id: id.to_owned(),
                    name: spoken.clone(),
                    media: media.clone(),
                    video,
                    scroll: pictures.scroll.clone(),
                    page_focus: pictures.page_focus.clone(),
                    in_sheet: pictures.in_sheet,
                },
                &pictures.cache,
                table.map(|(_, dest)| dest),
                cx,
            );
            pictures.rows.playable.set(true);
            (Some(button), None)
        }
        _ => (None::<AnyElement>, None),
    };
    let open = UploadLink {
        id: format!("mdp-video-{id}").into(),
        label,
        url,
        content: LinkContent::OpenVideo(spoken),
    };
    let title = if details.is_some() {
        name
    } else {
        copy::video_unavailable(&media.alt)
    };
    let theme = cx.theme();
    let info = if note.is_some() {
        h_flex().flex_wrap().gap_x(px(8.))
    } else {
        v_flex()
    }
    .min_w_0()
    .max_w_full()
    .text_left()
    .line_height(px(18.))
    .child(div().text_size(px(13.)).child(title))
    .children(details.map(|text| {
        div()
            .text_size(px(12.))
            .text_color(theme.muted_foreground)
            .child(text)
    }));
    let playable = stage.is_some();
    let row = v_flex()
        .id(SharedString::from(format!("mdv-{id}")))
        .role(gpui::Role::Group)
        .w_full()
        .min_h(px(WORDS_HEIGHT))
        .justify_center()
        .gap(px(2.))
        .when(!playable, |row| {
            row.px(px(12.))
                .py(px(8.))
                .rounded(px(6.))
                .bg(theme.muted)
                .border_1()
                .border_color(theme.border)
        })
        .when(playable, |row| row.max_w(px(MAX_WIDTH)).gap(px(6.)))
        .children(stage)
        .child(
            h_flex()
                .w_full()
                .flex_wrap()
                .justify_between()
                .gap(px(6.))
                .child(info)
                .child(open),
        )
        .children(note.map(|text| {
            div()
                .text_size(px(12.))
                .line_height(px(17.))
                .text_left()
                .text_color(theme.muted_foreground)
                .child(text)
        }));
    v_flex()
        .relative()
        .w_full()
        .child(row)
        .when(allowed, |row| row.child(probe(id, pictures, media, true)))
        .into_any_element()
}

/// Where a click on a loaded picture goes: the author's link around it,
/// else the picture itself. The one place the click is decided; an in-app
/// viewer replaces it.
pub fn open_picture(item: &Item, media: &MediaRef, cx: &App) {
    let target = item.link.as_deref().unwrap_or(&media.url);
    crate::open::open_web_url(cx, target);
}

/// A loaded picture's name for assistive technology: what a click does.
fn picture_name(item: &Item, provider: &str) -> String {
    match &item.link {
        Some(url) => {
            let host = url
                .split_once("://")
                .map(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or(rest))
                .unwrap_or(url);
            copy::linked_image(&item.alt, host)
        }
        None => copy::open_image_on(provider, &item.alt),
    }
}

/// Whether a picture drawn at `drawn` from a source of `own` is a tall
/// one with words beside it: it leaves [`SIDE_TEXT_ROOM`] of the column
/// free, and at its own width it is taller than [`MAX_HEIGHT`].
pub fn has_side_text(drawn: (f32, f32), own: Option<(u32, u32)>) -> bool {
    let Some((w, h)) = own else {
        return false;
    };
    let height_at_column = if w as f32 > MAX_WIDTH {
        h as f32 * MAX_WIDTH / w as f32
    } else {
        h as f32
    };
    MAX_WIDTH - drawn.0 >= SIDE_TEXT_ROOM && height_at_column > MAX_HEIGHT
}

fn slot(
    id: &str,
    item: &Item,
    media: &MediaRef,
    alone: bool,
    pictures: &Pictures,
    cx: &App,
) -> AnyElement {
    let cache = pictures.cache.read(cx);
    if video_stage(&media.url, cx) > 0 {
        return video(id, media, pictures, None, cx);
    }
    if !reserve_item(id) {
        let text = copy::image_not_loaded(&item.alt);
        return words(id, &text, Some(&text), None, None, cx);
    }
    let look = cache.look(media);
    let (width, height) = cache.size_of(media);
    let own = cache.sizes.get(&media.url).copied();
    let action = |slot: &Slot| action(id, item, media, &slot.action, pictures);
    let reserved = |body: AnyElement| {
        div()
            .relative()
            .flex_none()
            // A known size keeps its shape in a column narrower than it:
            // the height follows the width.
            .map(|d| match width {
                Some(w) => d.w(px(w)).max_w_full().aspect_ratio(w / height),
                None => d.w_full().h(px(height)),
            })
            .child(body)
            .child(probe(id, pictures, media, false))
            .into_any_element()
    };
    match look {
        Look::Decided(slot) => words(
            id,
            &slot.words,
            said(&slot),
            action(&slot),
            disclosure(&slot),
            cx,
        ),
        Look::Ended(slot) => div()
            .relative()
            .w_full()
            .child(words(
                id,
                &slot.words,
                said(&slot),
                action(&slot),
                disclosure(&slot),
                cx,
            ))
            .child(probe(id, pictures, media, false))
            .into_any_element(),
        Look::Loading => reserved(loading(id, cx)),
        Look::Picture(image) => {
            let picture = PictureView {
                id: SharedString::from(format!("mdp-{id}")),
                image,
                name: picture_name(item, &pictures.provider),
                item: item.clone(),
                media: media.clone(),
            }
            .into_any_element();
            let side = alone && width.is_some_and(|w| has_side_text((w, height), own));
            if !side {
                return reserved(picture);
            }
            let theme = cx.theme();
            h_flex()
                .w_full()
                .items_start()
                .gap(px(16.))
                .child(reserved(picture))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .items_start()
                        .gap(px(4.))
                        .pt(px(4.))
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(theme.muted_foreground)
                        .when(!item.alt.trim().is_empty(), |side| {
                            side.child(item.alt.trim().to_owned())
                        })
                        .child(open_button(id, "side", item, media, pictures)),
                )
                .into_any_element()
        }
    }
}

/// Records where the slot was laid out and asks for its picture once it is
/// near the reader.
fn probe(id: &str, pictures: &Pictures, media: &MediaRef, metadata: bool) -> AnyElement {
    let id = id.to_owned();
    let entry = PICTURES.with_borrow(|p| p.as_ref().and_then(|d| d.entry.clone()));
    let cache = pictures.cache.clone();
    let scroll = pictures.scroll.clone();
    let media = media.clone();
    canvas(
        move |bounds, window, cx| {
            // GPUI Fast may enlarge the paint mask for scroll overscan. Only
            // the visible page should determine how far ahead we download.
            let viewport = scroll.bounds().intersect(&window.content_mask().bounds);
            let scale = window.scale_factor();
            let wanted = cache.update(cx, |c, _| {
                c.record(
                    (&id, entry.as_deref()),
                    &media,
                    metadata,
                    bounds,
                    viewport,
                    scale,
                )
            });
            if wanted {
                let cache = cache.clone();
                let generation = cache.read(cx).generation;
                window.defer(cx, move |window, cx| {
                    cache.update(cx, |c, cx| {
                        if c.generation == generation {
                            c.want(&media, metadata, window, cx);
                        }
                    });
                });
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
    .into_any_element()
}

/// A loaded picture: a tab stop that opens it.
#[derive(IntoElement)]
struct PictureView {
    id: SharedString,
    image: Arc<RenderImage>,
    name: String,
    item: Item,
    media: MediaRef,
}

impl RenderOnce for PictureView {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = window
            .use_keyed_state(self.id.clone(), cx, |_, cx| {
                cx.focus_handle().tab_stop(true)
            })
            .read(cx)
            .clone();
        #[cfg(all(test, feature = "shots"))]
        SHOTS_FOCUS.with(|map| {
            map.borrow_mut()
                .insert(self.media.url.clone(), focus.clone())
        });
        let ring = focus.is_focused(window) && window.last_input_was_keyboard();
        let ring_color = cx.theme().ring;
        let (item, media) = (self.item, self.media);
        div()
            .id(self.id)
            .role(gpui::Role::Link)
            .aria_label(SharedString::from(self.name))
            .track_focus(&focus)
            .relative()
            .size_full()
            .cursor_pointer()
            // A click, and Return or Space while it has the keyboard.
            .on_click(move |_, _, cx| open_picture(&item, &media, cx))
            .child(img(ImageSource::Render(self.image)).size_full())
            .when(ring, |picture| {
                picture.child(
                    div()
                        .absolute()
                        .top(px(-3.))
                        .left(px(-3.))
                        .right(px(-3.))
                        .bottom(px(-3.))
                        .rounded(px(4.))
                        .border_2()
                        .border_color(ring_color),
                )
            })
    }
}

/// A slot's words beside its action: none when the action says them
/// ("Load image from HOST" is its own button).
fn said(slot: &Slot) -> Option<&str> {
    (!matches!(slot.action, SlotAction::Load { .. })).then_some(slot.words.as_str())
}

fn disclosure(slot: &Slot) -> Option<String> {
    match &slot.action {
        SlotAction::Load { .. } => Some(copy::LOAD_IMAGE_DISCLOSURE.to_owned()),
        _ => None,
    }
}

fn open_button(
    id: &str,
    key: &str,
    item: &Item,
    media: &MediaRef,
    pictures: &Pictures,
) -> AnyElement {
    let (item, media) = (item.clone(), media.clone());
    Button::new(SharedString::from(format!("mdp-{key}-{id}")))
        .link()
        .small()
        .role(gpui::Role::Link)
        .label(format!("Open on {}", pictures.provider))
        .on_click(move |_, _, cx| open_picture(&item, &media, cx))
        .into_any_element()
}

fn action(
    id: &str,
    item: &Item,
    media: &MediaRef,
    action: &SlotAction,
    pictures: &Pictures,
) -> Option<AnyElement> {
    let button = |key: &str, label: String| {
        Button::new(SharedString::from(format!("mdp-{key}-{id}")))
            .link()
            .small()
            .label(label)
    };
    let url = media.url.clone();
    let cache = pictures.cache.clone();
    Some(match action {
        SlotAction::None => return None,
        SlotAction::TryAgain => button("retry", copy::TRY_AGAIN.to_owned())
            .on_click(move |_, _, cx| cache.update(cx, |c, cx| c.try_again(&url, cx)))
            .into_any_element(),
        SlotAction::OpenOnProvider => open_button(id, "open", item, media, pictures),
        SlotAction::Load { host } => {
            let media = media.clone();
            button("load", copy::load_image_from(host))
                .on_click(move |_, _, cx| cache.update(cx, |c, cx| c.accept(&media, cx)))
                .into_any_element()
        }
    })
}

/// A picture's place while it loads: the size it keeps, words centred.
fn loading(id: &str, cx: &App) -> AnyElement {
    let theme = cx.theme();
    div()
        .id(SharedString::from(format!("mdw-{id}")))
        .role(gpui::Role::Image)
        .aria_label(SharedString::from(copy::IMAGE_LOADING))
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .bg(theme.muted)
        .border_1()
        .border_dashed()
        .border_color(theme.border)
        .text_size(px(12.))
        .text_color(theme.muted_foreground)
        .child(copy::IMAGE_LOADING)
        .into_any_element()
}

/// Words in place of a picture: leading-aligned, 12 pt in, at least
/// [`WORDS_HEIGHT`] for two lines and growing as they wrap. `label` is the
/// slot's whole name; `text` what is written beside the action.
fn words(
    id: &str,
    label: &str,
    text: Option<&str>,
    action: Option<AnyElement>,
    disclosure: Option<String>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    v_flex()
        .id(SharedString::from(format!("mdi-{id}")))
        .role(gpui::Role::Image)
        .aria_label(SharedString::from(label.to_owned()))
        .w_full()
        .min_h(px(WORDS_HEIGHT))
        .justify_center()
        .items_start()
        .gap(px(2.))
        .p(px(12.))
        .rounded(px(6.))
        .bg(theme.muted)
        .border_1()
        .border_dashed()
        .border_color(theme.border)
        .text_size(px(12.))
        .line_height(px(16.))
        .text_color(theme.muted_foreground)
        .children(text.map(str::to_owned))
        .children(action)
        .children(disclosure)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playback_requires_a_native_player_a_supported_format_and_a_bounded_size() {
        let clip = Video {
            format: Format::Mp4,
            bytes: Some(100 * 1024 * 1024),
            seconds: None,
            dimensions: None,
        };
        assert_eq!(offer(clip, false), Offer::LinkOnly);
        assert_eq!(offer(clip, true), Offer::Play(clip));
        let large = Video {
            bytes: Some(100 * 1024 * 1024 + 1),
            ..clip
        };
        assert_eq!(offer(large, false), Offer::LinkOnly);
        assert_eq!(offer(large, true), Offer::Note(LARGE));
        let webm = Video {
            format: Format::WebM,
            ..clip
        };
        assert_eq!(offer(webm, false), Offer::LinkOnly);
        assert_eq!(offer(webm, true), Offer::Note("WebM can’t play here"));
    }

    #[test]
    fn a_tall_picture_has_words_beside_it_when_there_is_room() {
        // 400 × 3000 is drawn 48 × 360: 612 pt free, and tall.
        assert!(has_side_text((48., 360.), Some((400, 3000))));
        // 600 × 1200 is drawn 180 × 360: 480 free, tall.
        assert!(has_side_text((180., 360.), Some((600, 1200))));
        // 1000 × 1000 is drawn 360 × 360: only 300 free, but tall at the
        // column's width (660 > 360): words beside it.
        assert!(has_side_text((360., 360.), Some((1000, 1000))));
        // 1600 × 900: drawn 640 × 360, no room.
        assert!(!has_side_text((640., 360.), Some((1600, 900))));
        // 300 × 200, small: room, but not tall.
        assert!(!has_side_text((300., 200.), Some((300, 200))));
        // A size from attributes alone: nothing known of the source.
        assert!(!has_side_text((100., 360.), None));
    }

    #[test]
    fn a_linked_image_is_a_picture_that_opens_its_link() {
        let upload =
            "https://github.com/user-attachments/assets/786f3c1a-2b4d-4e5f-8a9b-0c1d2e3f4a5b";
        let blocks = prmarmot_core::reader::comment::parse(
            &format!("[![Run](https://example.com/a.png)](https://ci.example/run/7) [![Map]({upload})](https://maps.example/)"),
            false,
        );
        let items = image_items(&blocks[0]).expect("images only");
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].link.as_deref(), Some("https://ci.example/run/7"));
        assert_eq!(items[1].alt, "Map");
        assert_eq!(
            picture_name(&items[1], "GitHub"),
            copy::linked_image("Map", "maps.example")
        );
        // Words in the paragraph: not a block of pictures.
        let blocks = prmarmot_core::reader::comment::parse(
            "See [![Run](https://example.com/a.png)](https://ci.example/run/7)",
            false,
        );
        assert_eq!(image_items(&blocks[0]), None);
    }

    /// One paragraph's pictures are one row; separate paragraphs are
    /// separate rows (fails before the parser said which is which: the
    /// row took every image block in a row).
    #[test]
    fn rows_follow_the_bodys_paragraphs() {
        let upload = |n: u32| {
            format!(
                "https://github.com/user-attachments/assets/0000000{n}-2b4d-4e5f-8a9b-0c1d2e3f4a5b"
            )
        };
        let body = format!(
            "![a]({}) ![b]({})\n\n![c]({})\n\n![d]({})\n![e]({}) ![f]({})",
            upload(1),
            upload(2),
            upload(3),
            upload(4),
            upload(5),
            upload(6)
        );
        let blocks = prmarmot_core::reader::comment::parse(&body, false);
        let sizes = |active| -> Vec<usize> {
            rows(&blocks, active)
                .iter()
                .map(|(_, run)| run.len())
                .collect()
        };
        // Without pictures every block is alone.
        assert_eq!(sizes(false), [1, 1, 1, 1, 1, 1]);
        assert_eq!(sizes(true), [2, 1, 3]);
    }
}
