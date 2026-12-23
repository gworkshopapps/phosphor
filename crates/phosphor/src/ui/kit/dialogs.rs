//! Every window and question box has one look: the same frame, air, title and row of buttons (owner, 2026-12-22:
//! "it seems crowded … a bit more unified please"). `dialog` = a window in the middle, `floating` = one with a place
//! of its own, `question` = a box that wants an answer before anything else, `answers` = the row of buttons
//! at the foot of either.

use crate::ui::*;

/// The air between a window's edge and what's in it, and between its title, text and buttons.
pub(crate) const WINDOW_PAD: i8 = 20;
pub(crate) const QUESTION_PAD: i8 = 24;
pub(crate) const BLOCK_GAP: f32 = 14.0;
/// Between two lines in a window.
const LINE_GAP: f32 = 8.0;
/// A window's title and its buttons.
const TITLE_SIZE: f32 = 16.0;
const ANSWER_H: f32 = 28.0;
const ANSWER_MIN_W: f32 = 84.0;
const ANSWER_GAP: f32 = 10.0;
/// Between what loses work and the buttons that don't: too far for a slip of the mouse.
const DANGER_GAP: f32 = 24.0;

/// How dark the app gets behind a question (egui's own 100 left the panels as strong as the box).
const BACKDROP: u8 = 170;
/// The colored edge round what waits for an answer.
const DECIDE_EDGE: f32 = 2.0;

/// The look of a box that waits for a decision (owner, 2026-12-23: the quit question and the update window "kinda get
/// lost in the main software UI"): deeper than every panel, with a colored edge. Windows that are only tools keep
/// the quiet frame.
fn decide_frame(frame: egui::Frame, visuals: &egui::Visuals, edge: Color32) -> egui::Frame {
    frame.fill(visuals.extreme_bg_color).stroke(Stroke::new(DECIDE_EDGE, edge))
}

/// Fields inside such a box: egui draws them in the box's own color, so they take the window's instead.
fn decide_fields(ui: &mut egui::Ui) {
    let v = ui.visuals_mut();
    v.extreme_bg_color = v.window_fill;
}

/// A window in the app's one look. Chain what an `egui::Window` takes, then `show`.
#[must_use = "You should call .show()"]
pub(crate) struct Dialog<'a> {
    window: egui::Window<'a>,
    help: Option<&'a str>,
    closable: bool,
    spacing: f32,
    decide: bool,
}

/// A window anywhere on the screen: its title on the left on the window's own color (no gray bar), the same air all
/// round. Give it its place with `.default_pos()` or `.anchor()`; one that belongs in the middle is a `dialog`.
pub(crate) fn floating<'a>(ctx: &egui::Context, title: impl Into<egui::WidgetText>) -> Dialog<'a> {
    let title: egui::WidgetText = title.into();
    let window = egui::Window::new(RichText::new(title.text()).size(TITLE_SIZE).strong()).collapsible(false);
    let framed = framed(window, egui::Frame::window(&ctx.global_style()));
    Dialog { window: framed, help: None, closable: false, spacing: LINE_GAP, decide: false }
}

/// The air round a window and its title row, in `frame`'s colors.
fn framed(window: egui::Window<'_>, frame: egui::Frame) -> egui::Window<'_> {
    let pad = WINDOW_PAD;
    window
        .frame(frame.inner_margin(egui::Margin { left: pad, right: pad, top: 2, bottom: pad }))
        .title_frame(frame.stroke(Stroke::NONE).inner_margin(egui::Margin { left: pad, right: 14, top: 14, bottom: 8 }))
}

/// A dialog window: it opens in the middle of the app and can't fold up (egui puts a new window at the top left,
/// over the menu bar).
pub(crate) fn dialog<'a>(ctx: &egui::Context, title: impl Into<egui::WidgetText>) -> Dialog<'a> {
    floating(ctx, title).with(|w| w.pivot(egui::Align2::CENTER_CENTER).default_pos(ctx.content_rect().center()))
}

impl<'a> Dialog<'a> {
    /// Anything else an `egui::Window` can be told.
    pub(crate) fn with(mut self, f: impl FnOnce(egui::Window<'a>) -> egui::Window<'a>) -> Self {
        self.window = f(self.window);
        self
    }

    /// The X in the corner (Escape doesn't close a window: a show runs behind it).
    pub(crate) fn open(mut self, open: &'a mut bool) -> Self {
        self.closable = true;
        self.with(|w| w.open(open))
    }

    /// How the window is used: a small (i) beside the X, or words at its top when help is shown as words.
    pub(crate) fn help(mut self, text: &'a str) -> Self {
        self.help = Some(text);
        self
    }

    /// Lines closer together (a window that is one long list).
    pub(crate) fn tight(mut self) -> Self {
        self.spacing = 4.0;
        self
    }

    /// It waits for a decision: the same look as a `question` (it doesn't stop the rest of the app).
    pub(crate) fn decide(mut self, ctx: &egui::Context, on: bool) -> Self {
        if !on {
            return self;
        }
        self.decide = true;
        let style = ctx.global_style();
        self.with(|w| framed(w, decide_frame(egui::Frame::window(&style), &style.visuals, accent())))
    }

    pub(crate) fn id(self, id: egui::Id) -> Self {
        self.with(|w| w.id(id))
    }

    pub(crate) fn resizable(self, on: bool) -> Self {
        self.with(|w| w.resizable(on))
    }

    pub(crate) fn default_pos(self, at: egui::Pos2) -> Self {
        self.with(|w| w.default_pos(at))
    }

    pub(crate) fn current_pos(self, at: egui::Pos2) -> Self {
        self.with(|w| w.current_pos(at))
    }

    pub(crate) fn default_width(self, width: f32) -> Self {
        self.with(|w| w.default_width(width))
    }

    pub(crate) fn default_height(self, height: f32) -> Self {
        self.with(|w| w.default_height(height))
    }

    pub(crate) fn default_size(self, size: impl Into<egui::Vec2>) -> Self {
        self.with(|w| w.default_size(size))
    }

    pub(crate) fn show<R>(self, ctx: &egui::Context, body: impl FnOnce(&mut egui::Ui) -> R) -> Option<egui::InnerResponse<Option<R>>> {
        let Dialog { window, help, closable, spacing, decide } = self;
        // (The title row and the air above and below it: what the body can't have of the screen's height.)
        let most = (ctx.content_rect().height() - 90.0).max(80.0);
        window.show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = spacing;
            if decide {
                decide_fields(ui);
            }
            let tall = ui.id().with("body_height");
            if let Some(text) = help {
                if crate::ui::widgets::help_icons() {
                    title_tool(ui, closable, 0, |ui| crate::ui::help(ui, text));
                } else {
                    crate::ui::help(ui, text);
                }
            }
            // Taller than the screen (a small window, a large interface size): it scrolls, so its title and X stay in
            // reach. Only then: a scrolling body would keep every other window from fitting its height to what's in it.
            if ui.data(|d| d.get_temp::<f32>(tall)).unwrap_or(0.0) > most {
                let out = egui::ScrollArea::vertical().max_height(most).show(ui, body);
                ui.data_mut(|d| d.insert_temp(tall, out.content_size.y));
                return out.inner;
            }
            let top = ui.cursor().top();
            let r = body(ui);
            let height = ui.min_rect().bottom() - top;
            ui.data_mut(|d| d.insert_temp(tall, height));
            r
        })
    }
}

/// A small button in a window's title row, left of the X (`place` 0 = the nearest to it). Call it first in the body.
pub(crate) fn title_tool<R>(ui: &mut egui::Ui, closable: bool, place: usize, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let edge = ui.max_rect();
    // (The title row ends 10 above the body, and its middle is 10 above that.)
    let x = edge.right() - if closable { 32.0 } else { 11.0 } - 28.0 * place as f32;
    let rect = egui::Rect::from_center_size(egui::pos2(x, edge.top() - 20.0), egui::vec2(24.0, CONTROL_H));
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)), add).inner
}

/// What a button in a window's row does: its look.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Answer {
    /// The one thing the window is for (solid, the accent color).
    Main,
    /// Loses something (red).
    Danger,
    /// Something else that's fine to do (quiet).
    Other,
    /// Leaves everything as it was (quiet). Escape, the X and a click outside a question mean this too.
    Cancel,
}

/// The buttons at the foot of a window. Always in this order: what loses work on the left by itself, then on the
/// right the other thing, Cancel and the main button. Leave out what the window doesn't have.
#[derive(Clone, Copy, Default)]
pub(crate) struct Answers<'a> {
    pub main: Option<&'a str>,
    pub danger: Option<&'a str>,
    pub other: Option<&'a str>,
    pub cancel: Option<&'a str>,
    /// The main button can't be used yet (no name typed).
    pub main_off: bool,
    /// What the main button does, in more words (its tooltip).
    pub tip: Option<&'a str>,
    /// The same for the other button.
    pub other_tip: Option<&'a str>,
    /// A sentence of help: a small (i) at the left end of the row, or words above it when help is shown as words.
    pub note: Option<&'a str>,
}

/// Tests: where a button of the row was drawn.
#[cfg(test)]
fn answer_place(kind: Answer) -> egui::Id {
    egui::Id::new(("answer_place", kind as u8))
}

/// One button of the row.
fn answer_button(ui: &mut egui::Ui, kind: Answer, text: &str, width: f32, enabled: bool) -> egui::Response {
    let rest = ui.visuals().widgets.inactive;
    let (fill, over, ink) = match kind {
        Answer::Main => (accent(), accent(), Color32::from_gray(12)),
        Answer::Danger => (crate::theme::danger_fill(0.16), crate::theme::danger_fill(0.32), crate::theme::DANGER),
        _ => (rest.weak_bg_fill, ui.visuals().widgets.hovered.weak_bg_fill, rest.fg_stroke.color),
    };
    let r = ui
        .add_enabled_ui(enabled, |ui| {
            // (Its own fill and no outline in every state; egui's hover outline is the accent color, green around red.)
            ui.spacing_mut().button_padding.x = 4.0;
            let w = &mut ui.visuals_mut().widgets;
            for (state, fill) in [(&mut w.inactive, fill), (&mut w.hovered, over), (&mut w.active, over)] {
                state.weak_bg_fill = fill;
                state.bg_fill = fill;
                state.bg_stroke.color = Color32::TRANSPARENT;
            }
            let mut words = RichText::new(text).color(ink);
            if kind == Answer::Main {
                words = words.strong();
            }
            // (`add_sized` centers the words, also on a button as wide as the window.)
            ui.add_sized(egui::vec2(width, ANSWER_H), egui::Button::new(words).corner_radius(6.0).wrap_mode(egui::TextWrapMode::Truncate))
        })
        .inner;
    // (Not mappable: these answer a question. In Map mode they're pressed, not linked.)
    #[cfg(test)]
    ui.data_mut(|d| d.insert_temp(answer_place(kind), r.rect));
    if enabled && (r.has_focus() || (kind == Answer::Main && r.hovered())) {
        ui.painter().rect_stroke(r.rect, 6.0, Stroke::new(1.5, Color32::WHITE.gamma_multiply(0.7)), StrokeKind::Inside);
    }
    r
}

/// The row of buttons at the foot of a window; says which one was clicked. Too narrow for one line (a long language, a
/// small window): one under the other, the main one first and what loses work last, by itself.
pub(crate) fn answers(ui: &mut egui::Ui, a: &Answers) -> Option<Answer> {
    let font = egui::TextStyle::Button.resolve(ui.style());
    // (+4: the main button's bold words are a little wider.)
    let wide = |ui: &egui::Ui, text: &str, air: f32| (ui.painter().layout_no_wrap(text.to_string(), font.clone(), Color32::WHITE).size().x + air + 4.0).max(ANSWER_MIN_W).ceil();
    // Long words (Japanese, German…): the buttons give up some of the air beside their words before they go one under
    // the other.
    let texts = [a.danger, a.other, a.cancel, a.main];
    let count = texts.iter().flatten().count() as f32;
    let row = texts.iter().flatten().map(|t| wide(ui, t, 28.0)).sum::<f32>() + ANSWER_GAP * (count - 1.0).max(0.0) + if a.danger.is_some() { DANGER_GAP } else { 0.0 } + if a.note.is_some() { 32.0 } else { 0.0 };
    let air = if row > ui.available_width() { 12.0 } else { 28.0 };
    let width = |ui: &egui::Ui, text: &str| wide(ui, text, air);
    let icon_note = a.note.filter(|_| crate::ui::widgets::help_icons());
    if let Some(text) = a.note.filter(|_| icon_note.is_none()) {
        crate::ui::help(ui, text);
    }
    let danger = a.danger.map(|t| (Answer::Danger, t, width(ui, t)));
    let safe: Vec<(Answer, &str, f32)> = [(Answer::Other, a.other), (Answer::Cancel, a.cancel), (Answer::Main, a.main)]
        .into_iter()
        .filter_map(|(k, t)| t.map(|t| (k, t, width(ui, t))))
        .collect();
    let safe_w = safe.iter().map(|b| b.2).sum::<f32>() + ANSWER_GAP * safe.len().saturating_sub(1) as f32;
    let note_w = if icon_note.is_some() { 32.0 } else { 0.0 };
    let need = safe_w + note_w + danger.map_or(0.0, |d| d.2 + DANGER_GAP);
    let room = ui.available_width();
    let on = |k: Answer| k != Answer::Main || !a.main_off;
    let tipped = |k: Answer, r: egui::Response| match a.tip {
        Some(tip) if k == Answer::Main => r.on_hover_text(tip).on_disabled_hover_text(tip),
        _ => match a.other_tip {
            Some(tip) if k == Answer::Other => r.on_hover_text(tip),
            _ => r,
        },
    };
    let mut clicked = None;
    ui.add_space(BLOCK_GAP - ui.spacing().item_spacing.y);
    if need <= room {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            if let Some((k, t, w)) = danger
                && answer_button(ui, k, t, w, true).clicked()
            {
                clicked = Some(k);
            }
            if let Some(text) = icon_note {
                ui.allocate_ui_with_layout(egui::vec2(note_w, ANSWER_H), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.set_min_width(note_w);
                    crate::ui::help(ui, text);
                });
            }
            ui.add_space(room - safe_w - note_w - danger.map_or(0.0, |d| d.2));
            for (i, &(k, t, w)) in safe.iter().enumerate() {
                if i > 0 {
                    ui.add_space(ANSWER_GAP);
                }
                if tipped(k, answer_button(ui, k, t, w, on(k))).clicked() {
                    clicked = Some(k);
                }
            }
        });
    } else {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = ANSWER_GAP;
            for &(k, t, _) in safe.iter().rev() {
                if tipped(k, answer_button(ui, k, t, room, on(k))).clicked() {
                    clicked = Some(k);
                }
            }
            if let Some(text) = icon_note {
                crate::ui::help(ui, text);
            }
            if let Some((k, t, _)) = danger {
                ui.add_space(DANGER_GAP - ANSWER_GAP);
                if answer_button(ui, k, t, room, true).clicked() {
                    clicked = Some(k);
                }
            }
        });
    }
    clicked
}

/// A question in the middle of the app that waits for its answer: a title, what `body` draws, the buttons. Escape, the
/// X and a click outside are Cancel (a question without a Cancel has to be answered). Enter is the main button,
/// never the one that loses something. None while it's still open.
pub(crate) fn question(ctx: &egui::Context, id: &str, title: &str, a: &Answers, body: impl FnOnce(&mut egui::Ui)) -> Option<Answer> {
    let screen = ctx.content_rect();
    let pad = QUESTION_PAD as f32 * 2.0;
    let width = (screen.width() - pad - 24.0).clamp(160.0, 460.0);
    let style = ctx.global_style();
    // (Orange when an answer loses something, the accent color when none does.)
    let edge = if a.danger.is_some() { crate::theme::WARN } else { accent() };
    let frame = decide_frame(egui::Frame::window(&style), &style.visuals, edge).inner_margin(QUESTION_PAD);
    let ask = egui::Modal::new(egui::Id::new(id)).frame(frame).backdrop_color(Color32::from_black_alpha(BACKDROP));
    let modal = crate::ui::without_map_mode(ctx, || ask.show(ctx, |ui| {
        ui.set_width(width);
        decide_fields(ui);
        let mut answer = None;
        let closable = a.cancel.is_some();
        // The title, with the X in the corner.
        let top = ui.cursor().min;
        ui.allocate_ui(egui::vec2(width - if closable { 28.0 } else { 0.0 }, 0.0), |ui| {
            ui.add(egui::Label::new(RichText::new(title).size(TITLE_SIZE).strong()).wrap());
        });
        if closable {
            let corner = egui::Rect::from_min_size(egui::pos2(top.x + width - 18.0, top.y - 2.0), egui::vec2(22.0, 22.0));
            let x = ui.put(corner, egui::Button::new(RichText::new(icon::X).size(14.0)).frame(false));
            if x.clicked() {
                answer = Some(Answer::Cancel);
            }
        }
        ui.add_space(BLOCK_GAP - ui.spacing().item_spacing.y - 4.0);
        // (A long text in a small window scrolls; the buttons stay in sight.)
        egui::ScrollArea::vertical().max_height((screen.height() - 220.0).max(60.0)).show(ui, |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = LINE_GAP;
            body(ui);
        });
        answers(ui, a).or(answer)
    }));
    // (Enter alone: a shortcut pressed again, Cmd+Return, isn't a yes. With a button picked by Tab, Enter presses that.)
    let enter = a.main.is_some() && !a.main_off && ctx.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.command);
    match modal.inner {
        Some(answer) => Some(answer),
        None if enter => Some(Answer::Main),
        None if a.cancel.is_some() && modal.should_close() => Some(Answer::Cancel),
        None => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A question shown for a few frames, then `key` pressed: its answer.
    fn after(a: &Answers, key: egui::Key) -> Option<Answer> {
        let ctx = egui::Context::default();
        let mut got = None;
        for frame in 0..5 {
            let mut input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 600.0))), ..Default::default() };
            if frame == 3 {
                input.events.push(egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE });
            }
            let mut out = ctx.run_ui(input, |ui| {
                let ctx = ui.ctx().clone();
                got = got.or(question(&ctx, "test", "Sure?", a, |ui| {
                    ui.label("It goes.");
                }));
            });
            out.textures_delta.clear();
        }
        got
    }

    #[test]
    fn enter_is_the_main_button_and_never_the_one_that_loses_something() {
        let save = Answers { main: Some("Save"), danger: Some("Quit without saving"), cancel: Some("Cancel"), ..Default::default() };
        assert_eq!(after(&save, egui::Key::Enter), Some(Answer::Main));
        assert_eq!(after(&Answers { main_off: true, ..save }, egui::Key::Enter), None, "a main button that's off can't be pressed by key");
        let remove = Answers { danger: Some("Remove"), cancel: Some("Cancel"), ..Default::default() };
        assert_eq!(after(&remove, egui::Key::Enter), None);
    }

    #[test]
    fn escape_cancels_and_a_question_without_cancel_stays() {
        let remove = Answers { danger: Some("Remove"), cancel: Some("Cancel"), ..Default::default() };
        assert_eq!(after(&remove, egui::Key::Escape), Some(Answer::Cancel));
        let must = Answers { main: Some("Keep"), danger: Some("Open"), ..Default::default() };
        assert_eq!(after(&must, egui::Key::Escape), None);
    }

    /// Clicks the button whose words sit at `find` in the question, with Map mode on.
    fn clicked_in_map_mode(a: &Answers, find: Answer) -> Option<Answer> {
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 600.0));
        let mut got = None;
        let mut at = egui::Pos2::ZERO;
        for frame in 0..8 {
            let mut input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
            if frame >= 4 {
                input.events.push(egui::Event::PointerMoved(at));
            }
            if frame == 5 || frame == 6 {
                input.events.push(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: frame == 5, modifiers: Default::default() });
            }
            let mut out = ctx.run_ui(input, |ui| {
                let ctx = ui.ctx().clone();
                ctx.data_mut(|d| d.insert_temp(egui::Id::new(crate::ui::learn::MAP_MODE), true));
                got = got.or(question(&ctx, "test_map", "Save changes before quitting?", a, |ui| {
                    ui.label("This project has never been saved.");
                }));
                assert!(ctx.data(|d| d.get_temp::<bool>(egui::Id::new(crate::ui::learn::MAP_MODE))).unwrap(), "Map mode is still on afterwards");
            });
            out.textures_delta.clear();
            if frame == 3 {
                at = ctx.data(|d| d.get_temp::<egui::Rect>(answer_place(find))).expect("drawn").center();
            }
        }
        got
    }

    /// Report #450: with Map mode on, a click on "Save…", "Quit without saving" or Cancel linked the button instead of
    /// pressing it, and Phosphor couldn't be left.
    #[test]
    fn every_button_works_in_map_mode() {
        let save = Answers { main: Some("Save…"), danger: Some("Quit without saving"), other: Some("Another"), cancel: Some("Cancel"), ..Default::default() };
        for k in [Answer::Main, Answer::Danger, Answer::Other, Answer::Cancel] {
            assert_eq!(clicked_in_map_mode(&save, k), Some(k));
        }
    }
}
