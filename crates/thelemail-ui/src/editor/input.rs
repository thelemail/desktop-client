use std::ops::Range;

use gpui_kit::base::text::editor_host::{Caret, CaretAffinity};
use gpui_kit::{
    Bounds, ClipboardItem, Context, EntityInputHandler, Pixels, Point, UTF16Selection, Window, size,
};

use super::view::RichEditor;

impl EntityInputHandler for RichEditor {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let len = self.editor.len16();
        let range = range.start.min(len)..range.end.min(len);
        *adjusted_range = Some(range.clone());
        Some(self.editor.text16(range))
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let (range, reversed) = self.editor.selected_range16();
        Some(UTF16Selection { range, reversed })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.editor.marked_range16()
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.editor.unmark();
        self.system_composing = false;
        self.changed(cx);
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editor.replace_text16(range, text);
        self.system_composing = false;
        self.changed(cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        new_selected_range: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editor
            .replace_and_mark16(range, new_text, new_selected_range);
        self.system_composing = self.editor.is_composing();
        self.changed(cx);
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let outline = self.editor.outline();
        let start = outline.from16(range.start);
        let end = outline.from16(range.end.max(range.start));
        let Some(geometry) = self.geometry.get(&start.key) else {
            return Some(Bounds::new(
                element_bounds.origin,
                size(Pixels::ZERO, Pixels::ZERO),
            ));
        };
        let line = geometry.line_height();
        let origin = geometry.position_for_caret(Caret {
            index: start.offset,
            affinity: CaretAffinity::Downstream,
        });
        let right = if end.key == start.key {
            geometry.position_for_caret(Caret::upstream(end.offset)).x
        } else {
            origin.x
        };
        Some(Bounds::new(
            origin,
            size((right - origin.x).max(Pixels::ZERO), line),
        ))
    }

    fn character_index_for_point(
        &mut self,
        position: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let (target, _) = self.hit(position)?;
        Some(self.editor.outline().to16(target))
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.editor.len16())
    }

    fn set_selected_text_range(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editor.set_selected_range16(range);
        cx.notify();
    }

    fn paste(&mut self, item: ClipboardItem, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = item.text() {
            self.editor.paste_text(&text);
            self.changed(cx);
        }
    }
}
