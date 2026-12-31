//! Image annotation overlay for composer attachments. Clicking a pasted image
//! thumbnail opens a lightbox where regions are drawn as normalized rectangles;
//! sending draws the numbered colored boxes onto a copy of the image and sends
//! it with a short, stable, model-readable legend.
use super::*;

/// A drag shorter than this in either axis is treated as a stray click.
pub(super) const MIN_DRAG_PIXELS: f32 = 4.0;

const OVERLAY_PADDING: f32 = 20.0;
const HEADER_HEIGHT: f32 = 36.0;
const SECTION_GAP: f32 = 12.0;
const ROW_HEIGHT: f32 = 40.0;
const ROW_GAP: f32 = 8.0;
const FOOTER_PADDING: f32 = 10.0;
const INPUT_HEIGHT: f32 = 34.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AnnotationColor {
    Red,
    Yellow,
    Green,
    Blue,
    Purple,
}

impl AnnotationColor {
    pub(crate) const ALL: [Self; 5] = [
        Self::Red,
        Self::Yellow,
        Self::Green,
        Self::Blue,
        Self::Purple,
    ];

    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Red => "red",
            Self::Yellow => "yellow",
            Self::Green => "green",
            Self::Blue => "blue",
            Self::Purple => "purple",
        }
    }

    /// Label used in the annotation text sent to the model. The message format
    /// is fixed Chinese so the model always reads the same vocabulary.
    pub(crate) fn message_name(self) -> &'static str {
        match self {
            Self::Red => "红",
            Self::Yellow => "黄",
            Self::Green => "绿",
            Self::Blue => "蓝",
            Self::Purple => "紫",
        }
    }

    pub(crate) fn rgb8(self) -> [u8; 3] {
        match self {
            Self::Red => [0xE5, 0x48, 0x4D],
            Self::Yellow => [0xF5, 0xA5, 0x24],
            Self::Green => [0x30, 0xA4, 0x6C],
            Self::Blue => [0x3E, 0x63, 0xDD],
            Self::Purple => [0x8E, 0x4E, 0xC6],
        }
    }

    pub(crate) fn color(self) -> gpui::Rgba {
        let [r, g, b] = self.rgb8();
        gpui::rgb((u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b))
    }
}

/// Rectangle in normalized image coordinates: 0..1 from the top-left corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct NormalizedRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RegionAnnotation {
    pub rect: NormalizedRect,
    pub color: AnnotationColor,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FitRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl FitRect {
    pub(crate) fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x <= self.x + self.w && y >= self.y && y <= self.y + self.h
    }
}

/// Window-space geometry of the annotator for a given viewport, image aspect
/// ratio (width / height) and number of drawn regions.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct AnnotatorLayout {
    pub canvas: FitRect,
    pub fit: FitRect,
    pub footer_top: f32,
    pub footer_height: f32,
    pub viewport_w: f32,
}

/// Intrinsic aspect ratio from encoded image bytes, falling back to square.
pub(crate) fn image_aspect(bytes: &[u8]) -> f32 {
    image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()
        .and_then(|reader| reader.into_dimensions().ok())
        .map(|(width, height)| width.max(1) as f32 / height.max(1) as f32)
        .unwrap_or(1.0)
}

/// Letterboxed image rectangle inside `canvas` (window coordinates).
pub(crate) fn fit_image_rect(canvas: &FitRect, aspect: f32) -> FitRect {
    let aspect = if aspect.is_finite() && aspect > 0.0 {
        aspect
    } else {
        1.0
    };
    let canvas_aspect = canvas.w / canvas.h.max(1.0);
    let (w, h) = if canvas_aspect > aspect {
        (canvas.h * aspect, canvas.h)
    } else {
        (canvas.w, canvas.w / aspect)
    };
    FitRect {
        x: canvas.x + (canvas.w - w) / 2.0,
        y: canvas.y + (canvas.h - h) / 2.0,
        w,
        h,
    }
}

pub(crate) fn annotator_layout(
    viewport: gpui::Size<Pixels>,
    aspect: f32,
    region_count: usize,
) -> AnnotatorLayout {
    let viewport_w = f32::from(viewport.width).max(1.0);
    let viewport_h = f32::from(viewport.height).max(1.0);
    let rows = 1 + region_count;
    let natural_footer = FOOTER_PADDING * 2.0
        + rows as f32 * ROW_HEIGHT
        + rows.saturating_sub(1) as f32 * ROW_GAP;
    let footer_height = natural_footer.min((viewport_h * 0.45).max(ROW_HEIGHT + FOOTER_PADDING * 2.0));
    let footer_top = viewport_h - OVERLAY_PADDING - footer_height;
    let canvas_top = OVERLAY_PADDING + HEADER_HEIGHT + SECTION_GAP;
    let canvas = FitRect {
        x: OVERLAY_PADDING,
        y: canvas_top,
        w: (viewport_w - OVERLAY_PADDING * 2.0).max(40.0),
        h: (footer_top - SECTION_GAP - canvas_top).max(40.0),
    };
    let fit = fit_image_rect(&canvas, aspect);
    AnnotatorLayout {
        canvas,
        fit,
        footer_top,
        footer_height,
        viewport_w,
    }
}

/// Clamp a window-space point onto the image and normalize it to 0..1.
pub(crate) fn normalize_point(fit: &FitRect, x: f32, y: f32) -> (f32, f32) {
    (
        ((x - fit.x) / fit.w.max(1.0)).clamp(0.0, 1.0),
        ((y - fit.y) / fit.h.max(1.0)).clamp(0.0, 1.0),
    )
}

/// Normalized rectangle for a drag from `start` to `current` (window pixels).
/// Returns `None` for drags smaller than `MIN_DRAG_PIXELS` in either axis.
pub(crate) fn drag_rect(
    fit: &FitRect,
    start: (f32, f32),
    current: (f32, f32),
) -> Option<NormalizedRect> {
    if (current.0 - start.0).abs() < MIN_DRAG_PIXELS || (current.1 - start.1).abs() < MIN_DRAG_PIXELS {
        return None;
    }
    let (x0, y0) = normalize_point(fit, start.0, start.1);
    let (x1, y1) = normalize_point(fit, current.0, current.1);
    let rect = NormalizedRect {
        x: x0.min(x1),
        y: y0.min(y1),
        w: (x1 - x0).abs(),
        h: (y1 - y0).abs(),
    };
    (rect.w > 0.0 && rect.h > 0.0).then_some(rect)
}

/// Window-space rectangle of a normalized region inside the fitted image.
pub(crate) fn region_screen_rect(layout: &AnnotatorLayout, rect: &NormalizedRect) -> FitRect {
    FitRect {
        x: layout.fit.x + rect.x * layout.fit.w,
        y: layout.fit.y + rect.y * layout.fit.h,
        w: rect.w * layout.fit.w,
        h: rect.h * layout.fit.h,
    }
}

fn percent(value: f32) -> i32 {
    let rounded = (value * 100.0).round() as i32;
    // A drawn box is never empty, so never describe it as 0% wide or tall.
    if value > 0.0 { rounded.max(1) } else { 0 }
}

/// 3x5 pixel digit glyphs, one byte per row, bits 2..0 left to right.
const DIGIT_GLYPHS: [[u8; 5]; 10] = [
    [0b111, 0b101, 0b101, 0b101, 0b111],
    [0b010, 0b110, 0b010, 0b010, 0b111],
    [0b111, 0b001, 0b111, 0b100, 0b111],
    [0b111, 0b001, 0b111, 0b001, 0b111],
    [0b101, 0b101, 0b111, 0b001, 0b001],
    [0b111, 0b100, 0b111, 0b001, 0b111],
    [0b111, 0b100, 0b111, 0b101, 0b111],
    [0b111, 0b001, 0b001, 0b001, 0b001],
    [0b111, 0b101, 0b111, 0b101, 0b111],
    [0b111, 0b101, 0b111, 0b001, 0b111],
];

fn fill_rect(
    img: &mut image::RgbaImage,
    x0: i64,
    y0: i64,
    x1: i64,
    y1: i64,
    px: image::Rgba<u8>,
) {
    let x0 = x0.max(0);
    let y0 = y0.max(0);
    let x1 = x1.min(img.width() as i64);
    let y1 = y1.min(img.height() as i64);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    for y in y0..y1 {
        for x in x0..x1 {
            img.put_pixel(x as u32, y as u32, px);
        }
    }
}

fn outline_rect(
    img: &mut image::RgbaImage,
    x0: i64,
    y0: i64,
    x1: i64,
    y1: i64,
    thickness: i64,
    px: image::Rgba<u8>,
) {
    fill_rect(img, x0, y0, x1, y0 + thickness, px);
    fill_rect(img, x0, y1 - thickness, x1, y1, px);
    fill_rect(img, x0, y0, x0 + thickness, y1, px);
    fill_rect(img, x1 - thickness, y0, x1, y1, px);
}

/// Draw the numbered colored boxes onto a copy of the image and encode it as
/// lossless PNG. Returns `None` when there is nothing to draw or the bytes do
/// not decode, so the caller can keep the pristine original.
pub(crate) fn annotated_image_png(bytes: &[u8], regions: &[RegionAnnotation]) -> Option<Vec<u8>> {
    if regions.is_empty() {
        return None;
    }
    let mut canvas = image::load_from_memory(bytes).ok()?.to_rgba8();
    let width = canvas.width() as i64;
    let height = canvas.height() as i64;
    let min_dim = width.min(height);
    let stroke = (min_dim / 150).max(3);
    let unit = (min_dim / 150).max(2);
    for (index, region) in regions.iter().enumerate() {
        let rect = region.rect;
        let left = ((rect.x.clamp(0.0, 1.0) * width as f32).round() as i64).clamp(0, width - 1);
        let top = ((rect.y.clamp(0.0, 1.0) * height as f32).round() as i64).clamp(0, height - 1);
        let right = (((rect.x + rect.w).clamp(0.0, 1.0) * width as f32).round() as i64)
            .clamp(left + 1, width);
        let bottom = (((rect.y + rect.h).clamp(0.0, 1.0) * height as f32).round() as i64)
            .clamp(top + 1, height);
        let [r, g, b] = region.color.rgb8();
        let px = image::Rgba([r, g, b, 255]);
        outline_rect(&mut canvas, left, top, right, bottom, stroke, px);

        let label = (index + 1).to_string();
        let digits = label.len() as i64;
        let pad = unit;
        let badge_w = (4 * digits - 1) * unit + 2 * pad;
        let badge_h = 5 * unit + 2 * pad;
        let gap = stroke.max(1);
        let bx = left.min((width - badge_w).max(0));
        let by = if top - gap - badge_h >= 0 {
            top - gap - badge_h
        } else if bottom + gap + badge_h <= height {
            bottom + gap
        } else {
            (top + gap).min((height - badge_h).max(0))
        };
        fill_rect(&mut canvas, bx, by, bx + badge_w, by + badge_h, px);
        let digit_x = bx + pad;
        let digit_y = by + pad;
        let white = image::Rgba([255, 255, 255, 255]);
        for (position, ch) in label.bytes().enumerate() {
            let glyph = DIGIT_GLYPHS[(ch - b'0') as usize];
            let origin_x = digit_x + position as i64 * 4 * unit;
            for (row, bits) in glyph.iter().enumerate() {
                for col in 0..3 {
                    if bits & (1 << (2 - col)) != 0 {
                        let x = origin_x + col as i64 * unit;
                        let y = digit_y + row as i64 * unit;
                        fill_rect(&mut canvas, x, y, x + unit, y + unit, white);
                    }
                }
            }
        }
    }
    let mut png = std::io::Cursor::new(Vec::new());
    canvas.write_to(&mut png, image::ImageFormat::Png).ok()?;
    Some(png.into_inner())
}

fn annotated_image_encoded(encoded: &str, regions: &[RegionAnnotation]) -> Option<String> {
    let bytes = base64::engine::general_purpose::STANDARD.decode(encoded).ok()?;
    let png = annotated_image_png(&bytes, regions)?;
    Some(base64::engine::general_purpose::STANDARD.encode(png))
}

/// Stable annotation text sent to the model alongside the image.
pub(crate) fn annotation_message(
    image_number: usize,
    regions: &[RegionAnnotation],
    overall: &str,
) -> String {
    let overall = overall.trim();
    let mut out = format!("[图片 {image_number}]");
    if regions.is_empty() {
        if !overall.is_empty() {
            out.push_str(" 用户标注：\n");
            out.push_str(&format!("整体说明：{overall}"));
        }
        return out;
    }
    out.push_str(" 用户标注：\n");
    out.push_str("图中带编号的彩色边框是用户后加的标注，不属于图片内容；坐标为相对图片左上角的百分比。\n");
    for (index, region) in regions.iter().enumerate() {
        let rect = region.rect;
        out.push_str(&format!(
            "- 区域 {}（x={}%, y={}%, w={}%, h={}%，颜色：{}）",
            index + 1,
            percent(rect.x),
            percent(rect.y),
            percent(rect.w),
            percent(rect.h),
            region.color.message_name(),
        ));
        let text = region.text.trim();
        if !text.is_empty() {
            out.push('：');
            out.push_str(text);
        }
        out.push('\n');
    }
    if !overall.is_empty() {
        out.push_str(&format!("整体说明：{overall}\n"));
    }
    out.trim_end().to_string()
}

pub(super) struct Drag {
    pub(super) start: (f32, f32),
    pub(super) current: (f32, f32),
}

pub(super) struct Annotator {
    pub(super) attachment: usize,
    pub(super) color: AnnotationColor,
    pub(super) drag: Option<Drag>,
    pub(super) overall: Entity<PromptInput>,
    /// One text field per drawn region, in the same order as the attachment's
    /// `annotations`.
    pub(super) regions: Vec<Entity<PromptInput>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AnnotatorField {
    Overall,
    Region(usize),
}

fn annotation_field(
    cx: &mut Context<PromptInput>,
    placeholder: &'static str,
    initial: &str,
    field: AnnotatorField,
) -> Entity<PromptInput> {
    let parent = cx.entity().downgrade();
    let submit_parent = parent.clone();
    let cancel_parent = parent.clone();
    let change_parent = parent;
    let entity = cx.new(|cx| {
        PromptInput::new(cx, placeholder, move |content, _, window, app| {
            let _ = submit_parent.update(app, |this, cx| {
                this.submit_annotator_field(field, content, window, cx);
            });
        })
        .without_chrome()
        .without_command_completion()
        .with_on_change(move |content, app| {
            let _ = change_parent.update(app, |this, _| {
                this.set_annotator_field_text(field, content);
            });
        })
        .with_on_overlay_cancel(move |app| {
            let _ = cancel_parent.update(app, |this, cx| {
                this.close_annotator_inner(Some(field), cx)
            });
            true
        })
    });
    if !initial.is_empty() {
        entity.update(cx, |input, cx| input.set_content(initial.to_string(), cx));
    }
    entity
}

impl PromptInput {
    pub(crate) fn open_annotator(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(attachment) = self.attachments.get(index) else {
            return;
        };
        if attachment.preview.is_none() {
            return;
        }
        let overall_text = attachment.overall_note.clone();
        let region_texts = attachment
            .annotations
            .iter()
            .map(|region| region.text.clone())
            .collect::<Vec<_>>();
        let overall = annotation_field(
            cx,
            crate::i18n::tr("Describe this image…"),
            &overall_text,
            AnnotatorField::Overall,
        );
        let regions = region_texts
            .iter()
            .enumerate()
            .map(|(region, text)| {
                annotation_field(
                    cx,
                    crate::i18n::tr("Describe this region…"),
                    text,
                    AnnotatorField::Region(region),
                )
            })
            .collect::<Vec<_>>();
        let focus = overall.read(cx).focus_handle.clone();
        self.annotator = Some(Annotator {
            attachment: index,
            color: AnnotationColor::Red,
            drag: None,
            overall,
            regions,
        });
        self.attachment_preview = None;
        window.focus(&focus, cx);
        cx.notify();
    }

    pub(crate) fn close_annotator(&mut self, cx: &mut Context<Self>) {
        self.close_annotator_inner(None, cx);
    }

    fn close_annotator_inner(&mut self, skip: Option<AnnotatorField>, cx: &mut Context<Self>) {
        if self.annotator.is_none() {
            return;
        }
        self.sync_annotator_texts(skip, cx);
        self.annotator = None;
        cx.notify();
    }

    /// Mirror a typed field value into the attachment. Called from the field's
    /// own change handler, so it never reads another entity mid-update.
    fn set_annotator_field_text(&mut self, field: AnnotatorField, content: &str) {
        let Some(annotator) = &self.annotator else {
            return;
        };
        let Some(attachment) = self.attachments.get_mut(annotator.attachment) else {
            return;
        };
        let text = content.trim().to_string();
        match field {
            AnnotatorField::Overall => attachment.overall_note = text,
            AnnotatorField::Region(index) => {
                if let Some(region) = attachment.annotations.get_mut(index) {
                    region.text = text;
                }
            }
        }
    }

    /// Copy field contents into the attachment. A field that is currently
    /// being updated (its own submit or Escape handler) is skipped because
    /// its text is already mirrored by the change handler.
    fn sync_annotator_texts(&mut self, skip: Option<AnnotatorField>, cx: &App) {
        let Some(annotator) = &self.annotator else {
            return;
        };
        let overall = (skip != Some(AnnotatorField::Overall))
            .then(|| annotator.overall.read(cx).content.trim().to_string());
        let region_texts = annotator
            .regions
            .iter()
            .enumerate()
            .filter(|(index, _)| skip != Some(AnnotatorField::Region(*index)))
            .map(|(index, field)| (index, field.read(cx).content.trim().to_string()))
            .collect::<Vec<_>>();
        let Some(attachment) = self.attachments.get_mut(annotator.attachment) else {
            return;
        };
        if let Some(overall) = overall {
            attachment.overall_note = overall;
        }
        for (index, text) in region_texts {
            if let Some(region) = attachment.annotations.get_mut(index) {
                region.text = text;
            }
        }
    }

    fn submit_annotator_field(
        &mut self,
        field: AnnotatorField,
        content: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sync_annotator_texts(Some(field), cx);
        self.set_annotator_field_text(field, &content);
        self.send_annotation_inner(window, cx, Some(field));
    }

    /// Send the annotated attachment as its own user message and drop it from
    /// the composer strip. The composer draft and other attachments stay.
    pub(crate) fn send_annotation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.send_annotation_inner(window, cx, None);
    }

    fn send_annotation_inner(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        skip: Option<AnnotatorField>,
    ) {
        self.sync_annotator_texts(skip, cx);
        let Some(annotator) = self.annotator.as_ref() else {
            return;
        };
        let index = annotator.attachment;
        let Some(attachment) = self.attachments.get(index) else {
            self.annotator = None;
            cx.notify();
            return;
        };
        let message = annotation_message(1, &attachment.annotations, &attachment.overall_note);
        let images = vec![annotated_image_encoded(&attachment.encoded, &attachment.annotations)
            .map(|encoded| ("image/png".to_string(), encoded))
            .unwrap_or_else(|| (attachment.media_type.clone(), attachment.encoded.clone()))];
        let Some(send) = self.on_annotation_send.clone() else {
            return;
        };
        send(message, images, window, cx);
        self.attachments.remove(index);
        self.annotator = None;
        self.attachment_preview = None;
        self.update_attachment_count();
        window.focus(&self.focus_handle.clone(), cx);
        cx.notify();
    }

    fn set_annotator_color(&mut self, color: AnnotationColor, cx: &mut Context<Self>) {
        if let Some(annotator) = self.annotator.as_mut() {
            annotator.color = color;
            cx.notify();
        }
    }

    fn annotator_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(annotator) = self.annotator.as_mut() else {
            return;
        };
        let Some(attachment) = self.attachments.get(annotator.attachment) else {
            return;
        };
        let layout = annotator_layout(
            window.viewport_size(),
            attachment.aspect,
            attachment.annotations.len(),
        );
        let x = f32::from(event.position.x);
        let y = f32::from(event.position.y);
        if !layout.fit.contains(x, y) {
            return;
        }
        annotator.drag = Some(Drag {
            start: (x, y),
            current: (x, y),
        });
        cx.notify();
    }

    fn annotator_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(annotator) = self.annotator.as_mut() else {
            return;
        };
        let Some(drag) = annotator.drag.as_mut() else {
            return;
        };
        drag.current = (f32::from(event.position.x), f32::from(event.position.y));
        cx.notify();
    }

    fn annotator_mouse_up(
        &mut self,
        event: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(annotator) = self.annotator.as_mut() else {
            return;
        };
        let Some(drag) = annotator.drag.take() else {
            return;
        };
        let index = annotator.attachment;
        let color = annotator.color;
        let Some(attachment) = self.attachments.get(index) else {
            return;
        };
        let layout = annotator_layout(
            window.viewport_size(),
            attachment.aspect,
            attachment.annotations.len(),
        );
        let current = (f32::from(event.position.x), f32::from(event.position.y));
        let Some(rect) = drag_rect(&layout.fit, drag.start, current) else {
            cx.notify();
            return;
        };
        let field = annotation_field(
            cx,
            crate::i18n::tr("Describe this region…"),
            "",
            AnnotatorField::Region(attachment.annotations.len()),
        );
        let focus = field.read(cx).focus_handle.clone();
        self.attachments[index].annotations.push(RegionAnnotation {
            rect,
            color,
            text: String::new(),
        });
        if let Some(annotator) = self.annotator.as_mut() {
            annotator.regions.push(field);
        }
        window.focus(&focus, cx);
        cx.notify();
    }

    fn annotator_mouse_cancel(
        &mut self,
        _event: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(annotator) = self.annotator.as_mut()
            && annotator.drag.take().is_some()
        {
            cx.notify();
        }
    }

    pub(super) fn render_annotator(&self, window: &Window, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let annotator = self.annotator.as_ref()?;
        let attachment = self.attachments.get(annotator.attachment)?;
        let preview = attachment.preview.clone()?;
        let viewport = window.viewport_size();
        let layout = annotator_layout(viewport, attachment.aspect, attachment.annotations.len());
        let theme = Theme::global();

        let header = div()
            .absolute()
            .left(px(OVERLAY_PADDING))
            .top(px(OVERLAY_PADDING))
            .w(px((layout.viewport_w - OVERLAY_PADDING * 2.0).max(40.0)))
            .h(px(HEADER_HEIGHT))
            .flex()
            .items_center()
            .gap_2()
            .text_size(px(13.0))
            .text_color(theme.TEXT)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(crate::i18n::tr("Annotate image")),
            )
            .children(AnnotationColor::ALL.into_iter().map(|color| {
                let selected = annotator.color == color;
                div()
                    .id(gpui::ElementId::Name(
                        format!("annotator-color-{}", color.key()).into(),
                    ))
                    .debug_selector(move || format!("annotator-color-{}", color.key()))
                    .size(px(22.0))
                    .flex_none()
                    .rounded_full()
                    .bg(color.color())
                    .border_2()
                    .border_color(if selected {
                        theme.TEXT
                    } else {
                        gpui::transparent_black().into()
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.set_annotator_color(color, cx);
                    }))
                    .child(div().size(px(0.0)))
            }))
            .child(
                div()
                    .id("annotator-send")
                    .debug_selector(|| "annotator-send".into())
                    .px_3()
                    .py_1()
                    .rounded_full()
                    .bg(theme.ACCENT)
                    .text_color(theme.canvas_ink())
                    .cursor_pointer()
                    .child(crate::i18n::tr("Send"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.send_annotation(window, cx);
                    })),
            )
            .child(
                div()
                    .id("annotator-close")
                    .debug_selector(|| "annotator-close".into())
                    .px_3()
                    .py_1()
                    .rounded_full()
                    .bg(theme.TOOL_BG)
                    .text_color(theme.TEXT_DIM)
                    .cursor_pointer()
                    .child(crate::i18n::tr("Close"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.close_annotator(cx);
                    })),
            );

        let region_overlay = |rect: NormalizedRect,
                              color: AnnotationColor,
                              number: Option<usize>,
                              selected: bool| {
            let screen = region_screen_rect(&layout, &rect);
            let mut element = div()
                .absolute()
                .left(px(screen.x - layout.canvas.x))
                .top(px(screen.y - layout.canvas.y))
                .w(px(screen.w.max(1.0)))
                .h(px(screen.h.max(1.0)))
                .border_2()
                .border_color(color.color())
                .bg(color.color().opacity(0.16));
            if selected {
                element = element.debug_selector(|| "annotator-selection".into());
            }
            if let Some(number) = number {
                let id = number;
                element = element.child(
                    div()
                        .id(("annotator-region", id))
                        .debug_selector(move || format!("annotator-region-{id}"))
                        .absolute()
                        .top(px(-2.0))
                        .left(px(-2.0))
                        .px(px(4.0))
                        .rounded_full()
                        .bg(color.color())
                        .text_size(px(10.0))
                        .text_color(gpui::white())
                        .child((number + 1).to_string()),
                );
            }
            element
        };

        let drag_overlay = annotator.drag.as_ref().and_then(|drag| {
            drag_rect(&layout.fit, drag.start, drag.current)
                .map(|rect| region_overlay(rect, annotator.color, None, true))
        });

        let canvas = div()
            .id("annotator-canvas")
            .debug_selector(|| "annotator-canvas".into())
            .absolute()
            .left(px(layout.canvas.x))
            .top(px(layout.canvas.y))
            .w(px(layout.canvas.w))
            .h(px(layout.canvas.h))
            .overflow_hidden()
            .rounded_md()
            .bg(theme.PANEL_BG)
            .child(
                img(crate::image_cache::source(preview))
                    .debug_selector(|| "annotator-image".into())
                    .absolute()
                    .left(px(layout.fit.x - layout.canvas.x))
                    .top(px(layout.fit.y - layout.canvas.y))
                    .w(px(layout.fit.w))
                    .h(px(layout.fit.h))
                    .object_fit(gpui::ObjectFit::Fill),
            )
            .children(attachment.annotations.iter().enumerate().map(|(index, region)| {
                region_overlay(region.rect, region.color, Some(index), false)
            }))
            .children(drag_overlay);

        let mut rows = vec![div()
            .h(px(ROW_HEIGHT))
            .flex_none()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .w(px(64.0))
                    .flex_none()
                    .text_size(px(11.0))
                    .text_color(theme.TEXT_DIM)
                    .child(crate::i18n::tr("Overall note")),
            )
            .child(
                div()
                    .id("annotator-overall-input")
                    .debug_selector(|| "annotator-overall-input".into())
                    .flex_1()
                    .min_w_0()
                    .h(px(INPUT_HEIGHT))
                    .px_3()
                    .flex()
                    .items_center()
                    .rounded_full()
                    .border_1()
                    .border_color(theme.INPUT_BORDER)
                    .bg(theme.TOOL_BG)
                    .child(annotator.overall.clone()),
            )
            .into_any_element()];
        for (index, field) in annotator.regions.iter().enumerate() {
            let color = attachment
                .annotations
                .get(index)
                .map(|region| region.color)
                .unwrap_or(AnnotationColor::Red);
            rows.push(
                div()
                    .id(("annotator-region-row", index))
                    .debug_selector(move || format!("annotator-region-row-{index}"))
                    .h(px(ROW_HEIGHT))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .debug_selector(move || format!("annotator-region-number-{index}"))
                            .size(px(24.0))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .border_2()
                            .border_color(color.color())
                            .text_size(px(11.0))
                            .text_color(color.color())
                            .child((index + 1).to_string()),
                    )
                    .child(
                        div()
                            .id(("annotator-region-input", index))
                            .debug_selector(move || format!("annotator-region-input-{index}"))
                            .flex_1()
                            .min_w_0()
                            .h(px(INPUT_HEIGHT))
                            .px_3()
                            .flex()
                            .items_center()
                            .rounded_full()
                            .border_1()
                            .border_color(theme.INPUT_BORDER)
                            .bg(theme.TOOL_BG)
                            .child(field.clone()),
                    )
                    .into_any_element(),
            );
        }

        let footer = div()
            .id("annotator-footer")
            .absolute()
            .left(px(OVERLAY_PADDING))
            .top(px(layout.footer_top))
            .w(px((layout.viewport_w - OVERLAY_PADDING * 2.0).max(40.0)))
            .h(px(layout.footer_height))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(ROW_GAP))
            .p(px(FOOTER_PADDING))
            .children(rows);

        let overlay = div()
            .id("image-annotator")
            .debug_selector(|| "image-annotator".into())
            .relative()
            .w(viewport.width)
            .h(viewport.height)
            .bg(theme.PANEL_BG)
            .occlude()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::annotator_mouse_down))
            .on_mouse_move(cx.listener(Self::annotator_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::annotator_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::annotator_mouse_cancel))
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .child(header)
            .child(canvas)
            .child(footer);

        Some(
            gpui::deferred(
                gpui::anchored()
                    .position(point(px(0.0), px(0.0)))
                    .child(overlay),
            )
            .with_priority(110)
            .into_any_element(),
        )
    }
}

#[cfg(test)]
impl PromptInput {
    pub(crate) fn attach_image_for_test(
        &mut self,
        image: crate::clipboard_image::ClipboardImage,
        cx: &mut Context<Self>,
    ) {
        self.attach_image(image, cx);
        self.attachment_preview = None;
    }

    pub(crate) fn annotator_overall_for_test(&self) -> Option<Entity<PromptInput>> {
        self.annotator.as_ref().map(|annotator| annotator.overall.clone())
    }

    pub(crate) fn attachment_count_for_test(&self) -> usize {
        self.attachments.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fit() -> FitRect {
        // 1000x600 canvas holding a 4:3 image: 800x600 centered, 100px bars.
        fit_image_rect(
            &FitRect {
                x: 0.0,
                y: 0.0,
                w: 1000.0,
                h: 600.0,
            },
            4.0 / 3.0,
        )
    }

    #[test]
    fn fit_letterboxes_both_orientations_and_normalizes_clamped() {
        let wide = fit();
        assert_eq!(wide.x, 100.0);
        assert_eq!(wide.w, 800.0);
        assert_eq!(wide.y, 0.0);
        assert_eq!(wide.h, 600.0);
        // A tall image inside a wide canvas gets left/right bars.
        let tall = fit_image_rect(
            &FitRect {
                x: 10.0,
                y: 20.0,
                w: 400.0,
                h: 400.0,
            },
            0.5,
        );
        assert_eq!(tall, FitRect { x: 110.0, y: 20.0, w: 200.0, h: 400.0 });

        // Screen corners map to normalized corners regardless of letterbox.
        assert_eq!(normalize_point(&wide, 100.0, 0.0), (0.0, 0.0));
        assert_eq!(normalize_point(&wide, 900.0, 600.0), (1.0, 1.0));
        assert_eq!(normalize_point(&wide, 500.0, 300.0), (0.5, 0.5));
        // Points in the letterbox or beyond the window clamp to 0..1.
        assert_eq!(normalize_point(&wide, 0.0, -50.0), (0.0, 0.0));
        assert_eq!(normalize_point(&wide, 2000.0, 900.0), (1.0, 1.0));
    }

    #[test]
    fn drag_rect_filters_small_moves_and_clamps_to_image() {
        let wide = fit();
        assert_eq!(drag_rect(&wide, (200.0, 100.0), (202.0, 300.0)), None);
        assert_eq!(drag_rect(&wide, (200.0, 100.0), (600.0, 102.0)), None);
        assert_eq!(drag_rect(&wide, (200.0, 100.0), (200.0, 100.0)), None);

        // Reverse drag (up-left) still yields a positive rectangle.
        let rect = drag_rect(&wide, (500.0, 300.0), (300.0, 150.0)).unwrap();
        assert!((rect.x - 0.25).abs() < 1e-6);
        assert!((rect.y - 0.25).abs() < 1e-6);
        assert!((rect.w - 0.25).abs() < 1e-6);
        assert!((rect.h - 0.25).abs() < 1e-6);

        // Dragging past the image edge clamps the box to the image.
        let clamped = drag_rect(&wide, (820.0, 500.0), (1500.0, 900.0)).unwrap();
        assert!((clamped.x - 0.9).abs() < 1e-6);
        assert!((clamped.y - (500.0 / 600.0)).abs() < 1e-6);
        assert!((clamped.x + clamped.w - 1.0).abs() < 1e-6);
        assert!((clamped.y + clamped.h - 1.0).abs() < 1e-6);
    }

    fn region(x: f32, y: f32, w: f32, h: f32, color: AnnotationColor, text: &str) -> RegionAnnotation {
        RegionAnnotation {
            rect: NormalizedRect { x, y, w, h },
            color,
            text: text.into(),
        }
    }

    #[test]
    fn annotation_message_matches_the_golden_format() {
        let regions = vec![
            region(0.12, 0.20, 0.30, 0.15, AnnotationColor::Red, "这里有个按钮没对齐"),
            region(0.50, 0.10, 0.20, 0.20, AnnotationColor::Blue, "这块文字错了"),
        ];
        assert_eq!(
            annotation_message(1, &regions, "请把这两处改掉"),
            "[图片 1] 用户标注：\n\
             图中带编号的彩色边框是用户后加的标注，不属于图片内容；坐标为相对图片左上角的百分比。\n\
             - 区域 1（x=12%, y=20%, w=30%, h=15%，颜色：红）：这里有个按钮没对齐\n\
             - 区域 2（x=50%, y=10%, w=20%, h=20%，颜色：蓝）：这块文字错了\n\
             整体说明：请把这两处改掉"
        );
    }

    #[test]
    fn annotation_message_handles_every_empty_combination() {
        // Image only: still names the image the text refers to.
        assert_eq!(annotation_message(1, &[], ""), "[图片 1]");
        assert_eq!(annotation_message(1, &[], "   "), "[图片 1]");
        // Overall note without regions.
        assert_eq!(
            annotation_message(1, &[], "make it brighter"),
            "[图片 1] 用户标注：\n整体说明：make it brighter"
        );
        // Regions without an overall note omit the empty overall line.
        let regions = vec![region(0.25, 0.5, 0.5, 0.25, AnnotationColor::Green, "这里")];
        let message = annotation_message(1, &regions, "  ");
        assert_eq!(
            message,
            "[图片 1] 用户标注：\n\
             图中带编号的彩色边框是用户后加的标注，不属于图片内容；坐标为相对图片左上角的百分比。\n\
             - 区域 1（x=25%, y=50%, w=50%, h=25%，颜色：绿）：这里"
        );
        assert!(!message.contains("整体说明"));
        // Empty region description keeps the geometry without a dangling colon.
        let empty = vec![region(0.1, 0.2, 0.3, 0.4, AnnotationColor::Purple, "")];
        assert_eq!(
            annotation_message(1, &empty, ""),
            "[图片 1] 用户标注：\n\
             图中带编号的彩色边框是用户后加的标注，不属于图片内容；坐标为相对图片左上角的百分比。\n\
             - 区域 1（x=10%, y=20%, w=30%, h=40%，颜色：紫）"
        );
        // Percentages round to whole numbers and every color name is stable.
        let rounded = vec![region(0.126, 0.334, 0.501, 0.999, AnnotationColor::Yellow, "x")];
        let text = annotation_message(1, &rounded, "");
        assert!(text.contains("x=13%, y=33%, w=50%, h=100%，颜色：黄"), "{text}");
        // A tiny non-empty box never rounds down to a zero-sized description.
        let tiny = vec![region(0.5, 0.5, 0.002, 0.003, AnnotationColor::Red, "")];
        let text = annotation_message(1, &tiny, "");
        assert!(text.contains("x=50%, y=50%, w=1%, h=1%，颜色：红"), "{text}");
    }

    fn white_png(width: u32, height: u32) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(width, height, image::Rgba([255, 255, 255, 255]));
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn annotated_image_draws_outline_and_numbered_badge_without_covering_interior() {
        let original = white_png(400, 300);
        let regions = vec![region(0.25, 0.25, 0.5, 0.5, AnnotationColor::Red, "")];
        let png = annotated_image_png(&original, &regions).expect("regions draw");
        let out = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(out.dimensions(), (400, 300));
        let red = image::Rgba([0xE5, 0x48, 0x4D, 255]);
        let white = image::Rgba([255, 255, 255, 255]);
        // The border is drawn on the normalized rectangle's edge, inside it.
        assert_eq!(*out.get_pixel(100, 150), red);
        assert_eq!(*out.get_pixel(298, 150), red);
        // Interior and outside stay untouched: no fill, no pixel loss.
        assert_eq!(*out.get_pixel(200, 150), white);
        assert_eq!(*out.get_pixel(50, 50), white);
        // The number badge sits above the box: colored plate with a white digit.
        // 300px tall image -> unit 2, badge 10x14 at x=100, y=58.
        assert_eq!(*out.get_pixel(101, 59), red);
        let mut digit_pixels = 0;
        for y in 58..72 {
            for x in 100..110 {
                if *out.get_pixel(x, y) == white {
                    digit_pixels += 1;
                }
            }
        }
        assert!(digit_pixels > 0, "the white digit is visible on the badge");

        // Without regions the original bytes are kept untouched.
        assert!(annotated_image_png(&original, &[]).is_none());
    }

    #[test]
    fn annotated_image_preview_when_requested() {
        let Some(path) = std::env::var_os("ANNOTATOR_PREVIEW_OUT") else {
            return;
        };
        let original = test_image();
        let regions = vec![
            region(0.08, 0.12, 0.24, 0.18, AnnotationColor::Red, "这里有个按钮没对齐"),
            region(0.55, 0.55, 0.3, 0.25, AnnotationColor::Blue, "这块文字错了"),
        ];
        let png = annotated_image_png(&original.bytes, &regions).unwrap();
        std::fs::write(path, png).unwrap();
        let message = annotation_message(1, &regions, "请把这两处改掉");
        println!("{message}");
    }

    fn test_image() -> crate::clipboard_image::ClipboardImage {
        crate::clipboard_image::ClipboardImage {
            media_type: "image/png".into(),
            bytes: include_bytes!("../../../assets/previews/image-preview.png").to_vec(),
            width: 640,
            height: 480,
        }
    }

    struct Sent(std::rc::Rc<std::cell::RefCell<Vec<(String, Vec<(String, String)>)>>>);

    fn annotator_input<'a>(
        cx: &'a mut gpui::TestAppContext,
    ) -> (
        Entity<PromptInput>,
        &'a mut gpui::VisualTestContext,
        Sent,
    ) {
        cx.update(bind_keys);
        let sent = Sent(std::rc::Rc::new(std::cell::RefCell::new(Vec::new())));
        let record = sent.0.clone();
        let (input, vcx) = cx.add_window_view(move |_, cx| {
            PromptInput::new(cx, "test", |_, _, _, _| {})
                .with_annotation_send(move |content, images, _, _| {
                    record.borrow_mut().push((content, images));
                })
        });
        (input, vcx, sent)
    }

    fn viewport(vcx: &mut gpui::VisualTestContext) -> gpui::Size<Pixels> {
        vcx.update(|window, _| window.viewport_size())
    }

    fn drag(
        vcx: &mut gpui::VisualTestContext,
        from: (f32, f32),
        to: (f32, f32),
    ) {
        let position = |(x, y): (f32, f32)| point(px(x), px(y));
        vcx.simulate_event(MouseDownEvent {
            position: position(from),
            button: MouseButton::Left,
            click_count: 1,
            ..Default::default()
        });
        vcx.simulate_event(MouseMoveEvent {
            position: position(to),
            ..Default::default()
        });
        vcx.simulate_event(MouseUpEvent {
            position: position(to),
            button: MouseButton::Left,
            click_count: 1,
            ..Default::default()
        });
        vcx.run_until_parked();
    }

    #[gpui::test]
    fn clicking_the_thumbnail_opens_the_annotator_and_esc_closes_it(cx: &mut gpui::TestAppContext) {
        let (input, vcx, _sent) = annotator_input(cx);
        vcx.update(|window, cx| {
            input.update(cx, |input, cx| {
                input.attach_image(test_image(), cx);
                input.attachment_preview = None;
                input.set_content("keep draft".into(), cx);
                cx.notify();
            });
            window.focus(&input.read(cx).focus_handle.clone(), cx);
        });
        vcx.run_until_parked();
        let thumb = vcx
            .debug_bounds("attachment-open-0")
            .expect("thumbnail paints");
        vcx.simulate_click(thumb.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("image-annotator").is_some());
        assert!(vcx.debug_bounds("annotator-overall-input").is_some());
        assert!(vcx.debug_bounds("annotator-canvas").is_some());
        // Opening the annotator does not consume the attachment or the draft.
        input.read_with(vcx, |input, _| {
            assert_eq!(input.attachments.len(), 1);
            assert_eq!(input.content.as_ref(), "keep draft");
        });
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("image-annotator").is_none());
        input.read_with(vcx, |input, _| {
            assert!(input.annotator.is_none());
            assert_eq!(input.attachments.len(), 1);
            assert_eq!(input.content.as_ref(), "keep draft");
        });
    }

    #[gpui::test]
    fn drawing_boxes_numbers_them_clamps_small_drags_and_keeps_them_on_reopen(
        cx: &mut gpui::TestAppContext,
    ) {
        let (input, vcx, _sent) = annotator_input(cx);
        vcx.update(|window, cx| {
            input.update(cx, |input, cx| {
                input.attach_image(test_image(), cx);
                input.attachment_preview = None;
                input.open_annotator(0, window, cx);
            });
        });
        vcx.run_until_parked();
        let layout = annotator_layout(viewport(vcx), 640.0 / 480.0, 0);
        let fit = layout.fit;

        // A tiny drag is ignored.
        drag(vcx, (fit.x + 50.0, fit.y + 50.0), (fit.x + 51.0, fit.y + 52.0));
        input.read_with(vcx, |input, _| {
            assert!(input.attachments[0].annotations.is_empty());
        });
        assert!(vcx.debug_bounds("annotator-region-row-0").is_none());

        // First box: quarter of the image from the top-left corner.
        drag(
            vcx,
            (fit.x, fit.y),
            (fit.x + fit.w * 0.5, fit.y + fit.h * 0.25),
        );
        vcx.run_until_parked();
        // The footer grew a row, so recompute the fitted image before the
        // second box. It is drawn bottom-right past the edge and clamps.
        let fit = annotator_layout(viewport(vcx), 640.0 / 480.0, 1).fit;
        drag(
            vcx,
            (fit.x + fit.w * 0.75, fit.y + fit.h * 0.75),
            (fit.x + fit.w + 20.0, fit.y + fit.h + 20.0),
        );
        input.read_with(vcx, |input, _| {
            let annotations = &input.attachments[0].annotations;
            assert_eq!(annotations.len(), 2);
            let first = annotations[0].rect;
            assert!((first.x).abs() < 1e-4);
            assert!((first.y).abs() < 1e-4);
            assert!((first.w - 0.5).abs() < 1e-4);
            assert!((first.h - 0.25).abs() < 1e-4);
            assert_eq!(annotations[0].color, AnnotationColor::Red);
            let second = annotations[1].rect;
            assert!((second.x - 0.75).abs() < 1e-4);
            assert!((second.y - 0.75).abs() < 1e-4);
            assert!((second.w - 0.25).abs() < 1e-4);
            assert!((second.h - 0.25).abs() < 1e-4);
            assert_eq!(annotations[1].color, AnnotationColor::Red);
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("annotator-region-row-0").is_some());
        assert!(vcx.debug_bounds("annotator-region-row-1").is_some());
        assert!(vcx.debug_bounds("annotator-region-number-1").is_some());
        assert!(vcx.debug_bounds("annotator-region-1").is_some());

        // Closing keeps the boxes; reopening shows the same two rows.
        input.update(vcx, |input, cx| input.close_annotator(cx));
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("image-annotator").is_none());
        vcx.update(|window, cx| {
            input.update(cx, |input, cx| input.open_annotator(0, window, cx));
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("annotator-region-row-0").is_some());
        assert!(vcx.debug_bounds("annotator-region-row-1").is_some());
        input.read_with(vcx, |input, _| {
            assert_eq!(input.attachments[0].annotations.len(), 2);
        });
    }

    #[gpui::test]
    fn color_switch_enter_and_send_produce_the_annotated_message(cx: &mut gpui::TestAppContext) {
        let (input, vcx, sent) = annotator_input(cx);
        vcx.update(|window, cx| {
            input.update(cx, |input, cx| {
                input.attach_image(test_image(), cx);
                input.attachment_preview = None;
                input.open_annotator(0, window, cx);
            });
        });
        vcx.run_until_parked();
        let layout = annotator_layout(viewport(vcx), 640.0 / 480.0, 0);
        let fit = layout.fit;
        drag(vcx, (fit.x, fit.y), (fit.x + fit.w * 0.25, fit.y + fit.h * 0.25));

        // Switch to blue before drawing the second box.
        let blue = vcx.debug_bounds("annotator-color-blue").unwrap();
        vcx.simulate_click(blue.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        let layout = annotator_layout(viewport(vcx), 640.0 / 480.0, 1);
        let fit = layout.fit;
        drag(
            vcx,
            (fit.x + fit.w * 0.5, fit.y + fit.h * 0.5),
            (fit.x + fit.w * 0.75, fit.y + fit.h * 0.75),
        );
        input.read_with(vcx, |input, _| {
            assert_eq!(input.attachments[0].annotations[0].color, AnnotationColor::Red);
            assert_eq!(input.attachments[0].annotations[1].color, AnnotationColor::Blue);
        });
        vcx.run_until_parked();

        // Type a description into the second region field and confirm with Enter.
        let second = vcx.debug_bounds("annotator-region-input-1").unwrap();
        vcx.simulate_click(second.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        vcx.simulate_input("这块文字错了");
        vcx.run_until_parked();
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();

        let recorded = sent.0.borrow();
        assert_eq!(recorded.len(), 1, "Enter sends once");
        let (content, images) = &recorded[0];
        assert_eq!(
            content,
            "[图片 1] 用户标注：\n\
             图中带编号的彩色边框是用户后加的标注，不属于图片内容；坐标为相对图片左上角的百分比。\n\
             - 区域 1（x=0%, y=0%, w=25%, h=25%，颜色：红）\n\
             - 区域 2（x=50%, y=50%, w=25%, h=25%，颜色：蓝）：这块文字错了"
        );
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].0, "image/png");
        let original = test_image();
        let sent_bytes = base64::engine::general_purpose::STANDARD
            .decode(&images[0].1)
            .unwrap();
        assert_ne!(sent_bytes, original.bytes, "the sent image carries the drawn boxes");
        let sent = image::load_from_memory(&sent_bytes).unwrap().to_rgba8();
        let pristine = image::load_from_memory(&original.bytes).unwrap().to_rgba8();
        // The fixture file is 1000x600 regardless of its recorded test metadata.
        assert_eq!(sent.dimensions(), (1000, 600));
        // 600px tall -> 4px stroke; box 1 spans 0..250 x 0..150, box 2 500..750 x 300..450.
        let red = image::Rgba([0xE5, 0x48, 0x4D, 255]);
        let blue = image::Rgba([0x3E, 0x63, 0xDD, 255]);
        assert_eq!(*sent.get_pixel(2, 60), red);
        assert_eq!(*sent.get_pixel(501, 375), blue);
        // Interiors keep the pasted pixels instead of a translucent fill.
        assert_eq!(*sent.get_pixel(125, 75), *pristine.get_pixel(125, 75));
        assert_eq!(*sent.get_pixel(625, 375), *pristine.get_pixel(625, 375));
        // Numbered badges sit below box 1 (at the image top) and above box 2.
        assert_eq!(*sent.get_pixel(1, 155), red);
        assert_eq!(*sent.get_pixel(501, 269), blue);
        drop(recorded);
        // Sent attachments leave the strip and the annotator closes.
        input.read_with(vcx, |input, _| {
            assert!(input.attachments.is_empty());
            assert!(input.annotator.is_none());
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("image-annotator").is_none());
    }

    #[gpui::test]
    fn overall_note_and_image_only_sends_use_the_send_button(cx: &mut gpui::TestAppContext) {
        let (input, vcx, sent) = annotator_input(cx);
        vcx.update(|window, cx| {
            input.update(cx, |input, cx| {
                input.attach_image(test_image(), cx);
                input.attachment_preview = None;
                input.open_annotator(0, window, cx);
            });
        });
        vcx.run_until_parked();
        // Type an overall note and press Enter.
        vcx.simulate_input("make it brighter");
        vcx.run_until_parked();
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        {
            let recorded = sent.0.borrow();
            assert_eq!(recorded.len(), 1);
            assert_eq!(
                recorded[0].0,
                "[图片 1] 用户标注：\n整体说明：make it brighter"
            );
            assert_eq!(recorded[0].1.len(), 1);
        }
        input.read_with(vcx, |input, _| assert!(input.attachments.is_empty()));

        // Image only: the send button still names the image.
        vcx.update(|window, cx| {
            input.update(cx, |input, cx| {
                input.attach_image(test_image(), cx);
                input.attachment_preview = None;
                input.open_annotator(0, window, cx);
            });
        });
        vcx.run_until_parked();
        let send = vcx.debug_bounds("annotator-send").unwrap();
        vcx.simulate_click(send.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        {
            let recorded = sent.0.borrow();
            assert_eq!(recorded.len(), 2);
            assert_eq!(recorded[1].0, "[图片 1]");
            assert_eq!(recorded[1].1.len(), 1);
        }
        input.read_with(vcx, |input, _| {
            assert!(input.attachments.is_empty());
            assert!(input.annotator.is_none());
        });
    }

}
