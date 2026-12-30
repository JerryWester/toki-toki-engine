//! How the parts of a menu come and go: windows grow, pages and hints slide in.
//!
//! The steps are those of the game's movies (`POPUP_PAUSE.iggy`,
//! `CMN_MENU_BATTLE.iggy`, `BTNGUIDE.iggy`, `GUIDEWINDOW.iggy` and
//! `CMNTITLE_BATTLE.iggy`), one for each frame of 1/60 s. In between, the
//! engine blends two steps, so that faster screens get smooth motion.

use toki_formats::ems::Sprite;

use crate::hud::{HudPlace, HudText, Side, layout_scale, to_screen};
use crate::menu::{Hint, Page};
use crate::options::{Dialog, Emblem, Kind, Name, Pushed};

const FRAMES: f32 = 60.0;

/// The value at a frame, between two steps. The last one stays.
fn at(steps: &[f32], frame: f32) -> f32 {
    let last = steps.len() - 1;
    let before = (frame.max(0.0) as usize).min(last);
    let after = (before + 1).min(last);
    let share = (frame - before as f32).clamp(0.0, 1.0);
    steps[before] + (steps[after] - steps[before]) * share
}

/// One way of coming and going. What leaves always does so in the same time.
pub(crate) struct Motion {
    enter: Steps,
    leave: Steps,
}

struct Steps {
    alpha: &'static [f32],
    /// Pixels of the layout to the right of its place.
    x: &'static [f32],
    scale: &'static [f32],
}

const FADE_IN: &[f32] = &[0.0, 0.141, 0.281, 0.422, 0.57, 0.711, 0.852, 1.0];
const FADE_OUT: &[f32] = &[1.0, 0.801, 0.59, 0.391, 0.191, 0.0];
const LEAVE_FRAMES: f32 = 5.0;

/// The pause menu's window.
pub(crate) const WINDOW: Motion = Motion {
    enter: Steps {
        alpha: FADE_IN,
        x: &[0.0],
        scale: &[0.95, 0.964, 0.978, 0.992, 1.006, 1.02, 1.01, 1.0],
    },
    leave: Steps {
        alpha: FADE_OUT,
        x: &[0.0],
        scale: &[1.0, 0.99, 0.98, 0.97, 0.96, 0.95],
    },
};

/// A page of the options, from the left.
pub(crate) const PAGE: Motion = Motion {
    enter: Steps {
        alpha: &[0.0, 0.199, 0.398, 0.602, 0.801, 1.0],
        x: &[-100.0, -78.0, -56.0, -34.0, -12.0, 10.0, 4.95, 0.0],
        scale: &[1.0],
    },
    leave: Steps {
        alpha: FADE_OUT,
        x: &[0.0, -20.0, -40.0, -60.0, -80.0, -100.0],
        scale: &[1.0],
    },
};

/// The hints, from the right edge of the screen.
pub(crate) const HINTS: Motion = Motion {
    enter: Steps {
        alpha: FADE_IN,
        x: &[160.0, 137.1, 114.25, 91.4, 68.55, 45.7, 22.85, 0.0],
        scale: &[1.0],
    },
    leave: Steps {
        alpha: FADE_OUT,
        x: &[0.0, 32.0, 64.0, 96.0, 128.0, 160.0],
        scale: &[1.0],
    },
};

/// What only fades: the dark over the battle and the strip of the description.
pub(crate) const FADE: Motion = Motion {
    enter: Steps {
        alpha: FADE_IN,
        x: &[0.0],
        scale: &[1.0],
    },
    leave: Steps {
        alpha: FADE_OUT,
        x: &[0.0],
        scale: &[1.0],
    },
};

/// The emblem when another one takes its place. The game has no menu that
/// changes it; this is how the title grows and shrinks, in the time that the
/// other parts take.
pub(crate) const EMBLEM: Motion = Motion {
    enter: Steps {
        alpha: FADE_IN,
        x: &[0.0],
        scale: &[0.5, 0.571, 0.643, 0.714, 0.786, 0.857, 0.929, 1.0],
    },
    leave: Steps {
        alpha: FADE_OUT,
        x: &[0.0],
        scale: &[1.0, 0.9, 0.8, 0.7, 0.6, 0.5],
    },
};

/// The page's name slides in with the title.
pub(crate) const SUBTITLE: Motion = Motion {
    enter: Steps {
        alpha: FADE_IN,
        x: &[-40.0, -34.25, -28.55, -22.85, -17.1, -11.4, -5.7, 0.0],
        scale: &[1.0],
    },
    ..FADE
};

/// The parts of the title grow, the line "Options" first. Then follow the ring
/// of light with the marks, and the arcs with the disc behind them.
pub(crate) const TITLE_LINE: f32 = 0.0;
pub(crate) const TITLE_RING: f32 = 2.0;
pub(crate) const TITLE_DISC: f32 = 3.0;
const TITLE_FRAMES: f32 = 9.0;
/// The first page of the options comes in this much after its title (measured
/// in footage).
const PAGE_DELAY: f32 = 4.0;

/// The description's text, when it changes.
const TEXT_ALPHA: &[f32] = &[0.0, 0.191, 0.391, 0.59, 0.789, 1.0];
/// An arrow that is pushed: how far it moves outwards, and how much of its
/// colour turns to [`PUSH_COLOR`].
const PUSH_X: &[f32] = &[0.0, 2.0, 4.0, 6.0, 4.0, 2.0, 0.0];
const PUSH_TINT: &[f32] = &[0.0, 0.13, 0.26, 0.39, 0.39, 0.39, 0.0];
const PUSH_COLOR: [f32; 3] = [1.0, 0.89, 0.0];

/// How a part is drawn at a moment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Pose {
    pub alpha: f32,
    pub x: f32,
    pub scale: f32,
}

impl Pose {
    pub const STILL: Self = Self {
        alpha: 1.0,
        x: 0.0,
        scale: 1.0,
    };

    /// Applied to pictures that are placed on a screen of `size` pixels.
    /// `middle` is what they grow from, on the layout.
    pub fn sprites(self, sprites: &mut [Sprite], middle: [f32; 2], side: Side, size: (u32, u32)) {
        if self == Self::STILL {
            return;
        }
        let middle = to_screen(middle, side, size);
        let shift = [self.x * layout_scale(size), 0.0];
        for sprite in sprites {
            for corner in &mut sprite.corners {
                *corner = std::array::from_fn(|i| {
                    middle[i] + (corner[i] - middle[i]) * self.scale + shift[i]
                });
            }
            for color in &mut sprite.colors {
                color[3] *= self.alpha;
            }
        }
    }

    pub fn text(self, text: &mut [HudText], middle: [f32; 2]) {
        for line in text {
            line.color[3] *= self.alpha;
            line.size *= self.scale;
            if let HudPlace::Layout { x, y, .. } = &mut line.place {
                *x = middle[0] + (*x - middle[0]) * self.scale + self.x;
                *y = middle[1] + (*y - middle[1]) * self.scale;
            }
        }
    }
}

/// Where a part is on its way in or out.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Moment {
    is_leaving: bool,
    /// Frames since it began to come or go.
    frame: f32,
}

impl Moment {
    /// This many frames after it began to come or go.
    pub fn new(is_leaving: bool, frame: f32) -> Self {
        Self { is_leaving, frame }
    }

    pub fn pose(self, motion: &Motion) -> Pose {
        let steps = match self.is_leaving {
            true => &motion.leave,
            false => &motion.enter,
        };
        Pose {
            alpha: at(steps.alpha, self.frame),
            x: at(steps.x, self.frame),
            scale: at(steps.scale, self.frame),
        }
    }

    /// A part of the title that begins to grow `delay` frames after the first.
    pub fn title_pose(self, delay: f32) -> Pose {
        // It leaves the way it came, in the time that everything else takes.
        let frame = match self.is_leaving {
            true => TITLE_FRAMES * (1.0 - self.frame / LEAVE_FRAMES),
            false => self.frame,
        };
        let length = if delay == TITLE_LINE { 5.0 } else { 6.0 };
        let share = ((frame - delay) / length).clamp(0.0, 1.0);
        Pose {
            alpha: share,
            x: 0.0,
            scale: 0.5 + 0.5 * share,
        }
    }
}

/// A part of the menu that waits until the last one is gone.
#[derive(Debug)]
struct Layer<T> {
    /// What is drawn, and the second when it began to come or go.
    shown: Option<(T, f32)>,
    is_leaving: bool,
}

impl<T> Default for Layer<T> {
    fn default() -> Self {
        Self {
            shown: None,
            is_leaving: false,
        }
    }
}

impl<T> Layer<T> {
    /// What is there without having come in.
    fn settled(shown: Option<T>) -> Self {
        Self {
            shown: shown.map(|new| (new, f32::NEG_INFINITY)),
            is_leaving: false,
        }
    }

    fn update(&mut self, wanted: Option<T>, is_same: impl Fn(&T, &T) -> bool, seconds: f32) {
        let turned = |frame: f32, from: f32, to: f32| {
            // As much of it can be seen before as after.
            let share = (frame / from).clamp(0.0, 1.0);
            seconds - (1.0 - share) * to / FRAMES
        };
        let enter = (FADE_IN.len() - 1) as f32;
        let Some((shown, since)) = &mut self.shown else {
            self.shown = wanted.map(|new| (new, seconds));
            self.is_leaving = false;
            return;
        };
        let frame = (seconds - *since) * FRAMES;
        match wanted {
            Some(new) if is_same(&new, shown) => {
                *shown = new;
                if self.is_leaving {
                    *since = turned(frame, LEAVE_FRAMES, enter);
                    self.is_leaving = false;
                }
            }
            _ if !self.is_leaving => {
                *since = turned(frame, enter, LEAVE_FRAMES);
                self.is_leaving = true;
            }
            wanted if frame >= LEAVE_FRAMES => {
                let start = *since + LEAVE_FRAMES / FRAMES;
                // After a long frame, the new part still comes in whole.
                let start = start.max(seconds - 1.0 / FRAMES);
                self.shown = wanted.map(|new| (new, start));
                self.is_leaving = false;
            }
            _ => {}
        }
    }

    fn get(&self, seconds: f32) -> Option<(&T, Moment)> {
        self.shown.as_ref().map(|(shown, since)| {
            let moment = Moment {
                is_leaving: self.is_leaving,
                frame: (seconds - since) * FRAMES,
            };
            (shown, moment)
        })
    }
}

/// Everything that moves in the menus.
#[derive(Debug, Default)]
pub(crate) struct MenuMotion {
    seconds: f32,
    page: Layer<Page>,
    /// The dark over the battle.
    dim: Layer<(bool, f32)>,
    /// The title and the strip of the description, which stay while the pages
    /// of the options change.
    title: Layer<Option<&'static str>>,
    /// The emblem of the title that is shown.
    emblem: Layer<Emblem>,
    /// Whether the page is over a select screen ([`Options::is_in_select`]).
    is_in_select: bool,
    subtitle: Layer<Name>,
    hints: Layer<(Name, Vec<Hint>)>,
    /// The description, and since when it is there.
    description: (Name, f32),
    /// The window with a question over the page.
    dialog: Layer<Dialog>,
    /// Since when its answer is selected.
    answered: f32,
    /// The selected item, and since when.
    selected: Option<((Name, usize), f32)>,
    /// The arrow that was pushed last, and when.
    pushed: Option<(Pushed, f32)>,
}

/// What of a page moves on its own, at a moment.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Moves {
    pub seconds: f32,
    /// Seconds since the row was selected.
    pub selected_for: f32,
    /// A pushed arrow, and frames since then.
    pub pushed: Option<(Pushed, f32)>,
}

impl Moves {
    /// How far an arrow is from its place, and its colour.
    pub fn arrow(&self, row: usize, is_after: bool) -> (f32, [f32; 4]) {
        let [r, g, b] = PUSH_COLOR;
        match self.pushed {
            Some((pushed, frame)) if (pushed.row, pushed.is_after) == (row, is_after) => {
                let x = at(PUSH_X, frame);
                let x = if is_after { x } else { -x };
                (x, [r, g, b, at(PUSH_TINT, frame)])
            }
            _ => (0.0, [0.0; 4]),
        }
    }
}

impl MenuMotion {
    /// `page` is what is open now. `seconds` is a clock that also runs while
    /// the battle is paused.
    pub fn update(&mut self, page: Option<&Page>, seconds: f32) {
        self.seconds = seconds;
        // The training settings have no title but their window's.
        let is_options = |page: &Page| matches!(page, Page::Options(o) if o.kind != Kind::Training);
        let shown = |page: &Layer<Page>| page.shown.as_ref().map(|(page, _)| is_options(page));
        let before = shown(&self.page);
        self.page
            .update(page.cloned(), |a, b| a.name() == b.name(), seconds);
        // The next menu waits for the last one, and its title does too.
        let shown = shown(&self.page);
        if shown == Some(true)
            && before != shown
            && let Some((_, since)) = &mut self.page.shown
        {
            *since += PAGE_DELAY / FRAMES;
        }
        let rows = match page {
            Some(Page::Options(options)) if shown.is_some() => Some(options),
            _ => None,
        };
        let options = rows.filter(|_| shown == Some(true));
        if let Some(page) = page {
            self.is_in_select = matches!(page, Page::Options(options) if options.is_in_select());
        }
        let dim = page.and_then(|page| Some((is_options(page), page.dim()?)));
        self.dim.update(dim, |a, b| a == b, seconds);
        let title = options.map(|options| options.title);
        let shown_title = |layer: &Layer<_>| layer.shown.as_ref().map(|(title, _)| *title);
        let before = shown_title(&self.title);
        self.title.update(title, |a, b| a == b, seconds);
        // The emblem of a title that leaves goes with it, and that of a new
        // title comes with it.
        if let Some(options) = options.filter(|_| !self.title.is_leaving) {
            if shown_title(&self.title) == before {
                self.emblem.update(options.emblem, |a, b| a == b, seconds);
            } else {
                self.emblem = Layer::settled(options.emblem);
            }
        }
        let subtitle = options.map(|options| options.subtitle.clone());
        self.subtitle.update(subtitle, |a, b| a == b, seconds);
        let hints = page.map(|page| (page.name(), page.hints().to_vec()));
        self.hints.update(hints, |a, b| a.0 == b.0, seconds);

        let dialog = match page {
            Some(Page::Window(window)) => Some(window.dialog),
            _ => options.and_then(|options| options.dialog),
        };
        let answer = |layer: &Layer<Dialog>| layer.shown.as_ref().map(|(d, _)| d.answer);
        let before = answer(&self.dialog);
        self.dialog.update(dialog, |a, b| a.text == b.text, seconds);
        if answer(&self.dialog) != before {
            self.answered = seconds;
        }

        if let Some(options) = options
            && (options.description != self.description.0 || self.title.is_leaving)
        {
            self.description = (options.description.clone(), seconds);
        }
        if let Some(rows) = rows {
            if let Some(new) = rows.pushed
                && self.pushed.is_none_or(|(old, _)| old != new)
            {
                self.pushed = Some((new, seconds));
            }
        } else if page.is_none() {
            self.pushed = None;
        }
        if let Some((page, _)) = &self.page.shown
            && self
                .selected
                .as_ref()
                .is_none_or(|(item, _)| *item != page.selected())
        {
            self.selected = Some((page.selected(), seconds));
        }
    }

    /// The emblem beside the title. None for the clouds of the options.
    pub fn emblem(&self) -> Option<(Emblem, Pose)> {
        let (emblem, moment) = self.emblem.get(self.seconds)?;
        Some((*emblem, moment.pose(&EMBLEM)))
    }

    pub fn page(&self) -> Option<(&Page, Moment)> {
        self.page.get(self.seconds)
    }

    /// The window over the page, and seconds since its answer was selected.
    pub fn dialog(&self) -> Option<(&Dialog, Pose, f32)> {
        let (dialog, moment) = self.dialog.get(self.seconds)?;
        // One that waits for a key is gone at once, as in the game.
        let is_gone = moment.is_leaving && dialog.answer.is_none();
        let pose = moment.pose(&WINDOW);
        (!is_gone).then_some((dialog, pose, self.seconds - self.answered))
    }

    /// How dark the battle gets, and how far it is on its way there.
    pub fn dim(&self) -> Option<(f32, Pose)> {
        let (&(_, alpha), moment) = self.dim.get(self.seconds)?;
        Some((alpha, moment.pose(&FADE)))
    }

    pub fn title(&self) -> Option<Moment> {
        self.title.get(self.seconds).map(|(_, moment)| moment)
    }

    /// What the title says instead of "Options".
    pub fn title_line(&self) -> Option<&'static str> {
        *self.title.get(self.seconds)?.0
    }

    /// Whether the title is drawn here. The select screens have their own.
    pub fn has_title(&self) -> bool {
        !self.is_in_select
    }

    /// The page's name slides in with the title, but changes at its place.
    pub fn subtitle(&self) -> Option<(&str, Pose)> {
        if !self.has_title() {
            return None;
        }
        let (name, moment) = self.subtitle.get(self.seconds)?;
        let title = self.title()?;
        let x = title.pose(&SUBTITLE).x;
        let pose = moment.pose(&FADE);
        Some((name, Pose { x, ..pose }))
    }

    /// The description's text, and how much of it can be seen.
    pub fn description(&self) -> Option<(&str, f32)> {
        let (text, since) = &self.description;
        let strip = self.title()?.pose(&FADE).alpha;
        let alpha = at(TEXT_ALPHA, (self.seconds - since) * FRAMES);
        Some((text, alpha * strip))
    }

    pub fn hints(&self) -> Option<(&[Hint], Pose)> {
        let ((_, hints), moment) = self.hints.get(self.seconds)?;
        Some((hints, moment.pose(&HINTS)))
    }

    pub fn moves(&self) -> Moves {
        let since = |then: f32| self.seconds - then;
        Moves {
            seconds: self.seconds,
            selected_for: self.selected.as_ref().map_or(0.0, |(_, then)| since(*then)),
            pushed: (self.pushed).map(|(pushed, then)| (pushed, since(then) * FRAMES)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu::Menu;
    use crate::options::{Answer, Options};

    fn menu() -> Page {
        Page::Menu(Menu {
            items: vec![],
            selected: 0,
            hints: vec![Hint::Confirm],
        })
    }

    fn options(subtitle: &'static str) -> Page {
        Page::Options(Box::new(Options {
            kind: Kind::Values,
            title: None,
            emblem: None,
            tab: None,
            subtitle: subtitle.into(),
            rows: vec![],
            selected: 0,
            first: 0,
            description: subtitle.into(),
            hints: vec![Hint::Return],
            pushed: None,
            dialog: None,
            chart: None,
            palette: None,
            search: None,
            demonstration: None,
            details: None,
            teams: None,
            quests: None,
            online: None,
        }))
    }

    /// Runs the clock on by so many frames.
    fn run(motion: &mut MenuMotion, page: Option<&Page>, frames: u32) {
        for _ in 0..frames {
            motion.update(page, motion.seconds + 1.0 / FRAMES);
        }
    }

    fn page_pose(motion: &MenuMotion) -> (String, Pose) {
        let (page, moment) = motion.page().unwrap();
        let kind = if matches!(page, Page::Menu(_)) {
            &WINDOW
        } else {
            &PAGE
        };
        (page.name().into_owned(), moment.pose(kind))
    }

    #[test]
    fn a_window_grows_past_its_size_and_shrinks_away() {
        let mut motion = MenuMotion::default();
        run(&mut motion, Some(&menu()), 1);
        assert_eq!(page_pose(&motion).1.alpha, 0.0);
        run(&mut motion, Some(&menu()), 5);
        assert!((page_pose(&motion).1.scale - 1.02).abs() < 0.001);
        run(&mut motion, Some(&menu()), 30);
        assert_eq!(page_pose(&motion).1, Pose::STILL);
        assert_eq!(motion.hints().unwrap().1, Pose::STILL);

        run(&mut motion, None, 3);
        let pose = page_pose(&motion).1;
        assert!(pose.scale < 1.0 && (0.3..0.9).contains(&pose.alpha));
        run(&mut motion, None, 6);
        assert!(motion.page().is_none() && motion.dim().is_none());
        assert!(motion.hints().is_none());
    }

    #[test]
    fn one_page_leaves_before_the_next_comes() {
        let mut motion = MenuMotion::default();
        run(&mut motion, Some(&menu()), 30);
        run(&mut motion, Some(&options("One")), 3);
        assert_eq!(page_pose(&motion).0, menu().name());
        assert!(motion.title().is_none());
        run(&mut motion, Some(&options("One")), 30);
        assert_eq!(page_pose(&motion), ("One".into(), Pose::STILL));
        assert_eq!(motion.title().unwrap().title_pose(TITLE_DISC), Pose::STILL);
        assert_eq!(motion.description(), Some(("One", 1.0)));

        // The title stays between two pages.
        run(&mut motion, Some(&options("Two")), 3);
        assert_eq!(page_pose(&motion).0, "One");
        assert_eq!(motion.title().unwrap().title_pose(TITLE_DISC), Pose::STILL);
        assert_eq!(motion.dim(), Some((0.5, Pose::STILL)));
        run(&mut motion, Some(&options("Two")), 30);
        assert_eq!(page_pose(&motion), ("Two".into(), Pose::STILL));
        run(&mut motion, None, 10);
        assert!(motion.title().is_none() && motion.subtitle().is_none());
    }

    #[test]
    fn the_training_settings_come_without_the_title_of_the_options() {
        let mut page = options("Training Settings");
        if let Page::Options(options) = &mut page {
            options.kind = Kind::Training;
        }
        let mut motion = MenuMotion::default();
        run(&mut motion, Some(&menu()), 30);
        assert_eq!(motion.dim(), Some((0.5, Pose::STILL)));
        run(&mut motion, Some(&page), 30);
        assert_eq!(page_pose(&motion).0, "Training Settings");
        assert_eq!(motion.dim(), Some((0.28, Pose::STILL)));
        assert!(motion.title().is_none() && motion.subtitle().is_none());
        assert!(motion.description().is_none() && motion.hints().is_some());
    }

    #[test]
    fn a_change_of_mind_does_not_jump() {
        let mut motion = MenuMotion::default();
        run(&mut motion, Some(&menu()), 4);
        let mut last = page_pose(&motion).1.alpha;
        for page in [None, Some(menu()), None] {
            for _ in 0..2 {
                run(&mut motion, page.as_ref(), 1);
                let alpha = page_pose(&motion).1.alpha;
                assert!((alpha - last).abs() < 0.3, "{last} to {alpha}");
                last = alpha;
            }
        }
    }

    #[test]
    fn another_emblem_takes_the_place_of_the_last() {
        let page = |emblem| {
            let mut page = options("One");
            if let Page::Options(options) = &mut page {
                options.title = Some("Title");
                options.emblem = Some(emblem);
            }
            page
        };
        let (first, second) = (Emblem::MeditatingFighter, Emblem::Versus);
        let mut motion = MenuMotion::default();
        // It comes as a part of the title, not on its own.
        run(&mut motion, Some(&page(first)), 1);
        assert_eq!(motion.emblem(), Some((first, Pose::STILL)));
        run(&mut motion, Some(&page(first)), 30);

        run(&mut motion, Some(&page(second)), 4);
        let (emblem, pose) = motion.emblem().unwrap();
        assert!(emblem == first && pose.scale < 0.8 && pose.alpha < 0.5);
        run(&mut motion, Some(&page(second)), 5);
        let (emblem, pose) = motion.emblem().unwrap();
        assert!(emblem == second && pose.scale < 0.8 && pose.alpha < 0.6);
        run(&mut motion, Some(&page(second)), 10);
        assert_eq!(motion.emblem(), Some((second, Pose::STILL)));
        // The title and the rings stay.
        assert_eq!(motion.title().unwrap().title_pose(TITLE_DISC), Pose::STILL);

        // The options have the clouds, once this title and its emblem are gone.
        run(&mut motion, Some(&options("One")), 3);
        assert_eq!(motion.emblem(), Some((second, Pose::STILL)));
        run(&mut motion, Some(&options("One")), 30);
        assert_eq!(motion.emblem(), None);
        run(&mut motion, Some(&page(first)), 3);
        assert_eq!(motion.emblem(), None);
        run(&mut motion, Some(&page(first)), 30);
        assert_eq!(motion.emblem(), Some((first, Pose::STILL)));
    }

    #[test]
    fn a_pushed_arrow_moves_outwards_and_back() {
        let mut motion = MenuMotion::default();
        let push = |count| {
            let mut page = options("One");
            if let Page::Options(options) = &mut page {
                options.pushed = Some(Pushed {
                    row: 1,
                    is_after: false,
                    count,
                });
            }
            page
        };
        run(&mut motion, Some(&options("One")), 30);
        run(&mut motion, Some(&push(1)), 4);
        let (x, color) = motion.moves().arrow(1, false);
        assert!((x + 6.0).abs() < 0.01 && color[3] > 0.3);
        assert_eq!(motion.moves().arrow(1, true).0, 0.0);
        assert_eq!(motion.moves().arrow(0, false).0, 0.0);
        run(&mut motion, Some(&push(1)), 10);
        assert_eq!(motion.moves().arrow(1, false).0, 0.0);
        run(&mut motion, Some(&push(2)), 4);
        assert!(motion.moves().arrow(1, false).0 < -5.0);
    }

    #[test]
    fn a_question_grows_over_its_page() {
        let asking = |text, answer| {
            let mut page = options("One");
            if let Page::Options(options) = &mut page {
                options.dialog = Some(Dialog {
                    text,
                    answer,
                    is_waiting: answer.is_none(),
                });
            }
            page
        };
        let mut motion = MenuMotion::default();
        run(&mut motion, Some(&options("One")), 30);
        assert!(motion.dialog().is_none());
        run(&mut motion, Some(&asking("Which?", None)), 1);
        assert_eq!(motion.dialog().unwrap().1.alpha, 0.0);
        run(&mut motion, Some(&asking("Which?", None)), 30);
        assert_eq!(motion.dialog().unwrap().1, Pose::STILL);
        let sure = asking("Sure?", Some(Answer::Yes));
        run(&mut motion, Some(&sure), 1);
        assert!(motion.dialog().is_none());
        run(&mut motion, Some(&sure), 30);
        assert_eq!(motion.dialog().unwrap().0.text, "Sure?");
        assert_eq!(page_pose(&motion), ("One".into(), Pose::STILL));
        run(&mut motion, Some(&options("One")), 3);
        assert!(motion.dialog().unwrap().1.alpha < 1.0);
        run(&mut motion, Some(&options("One")), 6);
        assert!(motion.dialog().is_none());
    }
}
