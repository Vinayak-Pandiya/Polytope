//! Focus and navigation -- `PLAN.md` G5, `SPEC.md` section 13: keyboard and gamepad
//! traversal, visible focus.
//!
//! A widget takes part by carrying Bevy's `TabIndex`; a screen or panel is a
//! `TabGroup`. On top of Bevy's Tab order this adds:
//!
//! * **directions**: arrow keys and the D-pad move to the nearest widget that way,
//!   by where things are on the screen. A widget that uses arrows itself (a text
//!   field) keeps them; Tab and the D-pad always leave it. The shoulder buttons are
//!   Tab and Shift+Tab, the way past a long list;
//! * **scopes**: opening a panel with `TabGroup::modal()` moves the focus into it,
//!   nothing outside can be reached while the focus is there, and closing it gives
//!   the focus back;
//! * **scrolling**: a widget reached this way is scrolled into view;
//! * **the ring**: [`Style::focused`] follows the focus;
//! * **[`Activate`] and [`Dismiss`]**: Enter, Space, a click and the gamepad's south
//!   button all activate; Escape and the east button dismiss.
//!
//! A negative `TabIndex` is out of the Tab order but still reached by direction.
//! That is how a list works: the list has `TabIndex(0)`, its items `TabIndex(-1)`,
//! so Tab goes past the list as a whole, also from inside it, and a direction goes
//! to its items.

use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::input_focus::directional_navigation::{AutoNavigationConfig, FocusableArea};
use bevy::input_focus::navigator::find_best_candidate;
use bevy::input_focus::tab_navigation::{
    NavAction, TabGroup, TabIndex, TabNavigation, TabNavigationPlugin,
};
use bevy::input_focus::{AcquireFocus, FocusCause, FocusedInput, InputFocus, InputFocusVisible};
use bevy::math::CompassOctant;
use bevy::picking::events::{Click, Pointer};
use bevy::picking::pointer::PointerButton;
use bevy::prelude::*;
use bevy::text::EditableText;
use bevy::ui::{ScrollPosition, UiGlobalTransform, UiSystems};
use bevy::window::PrimaryWindow;

use crate::scroll::{DragScrolled, ScrollArea};
use crate::theme::Style;

/// Triggered on the focused or clicked widget: do what it does.
#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct Activate {
    pub entity: Entity,
}

/// Triggered on the focused widget, or on the window when nothing has focus, and
/// then on each ancestor: a panel that closes on it observes it.
#[derive(EntityEvent, Clone, Copy, Debug)]
#[entity_event(propagate, auto_propagate)]
pub struct Dismiss {
    pub entity: Entity,
}

/// On an open modal group: what had the focus before.
#[derive(Component)]
struct ReturnFocus(Option<Entity>);

#[derive(Default)]
pub struct FocusPlugin;

impl Plugin for FocusPlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<TabNavigationPlugin>() {
            app.add_plugins(TabNavigationPlugin);
        }
        app.init_resource::<DragScrolled>()
            .add_observer(before_tab)
            .add_observer(on_key)
            .add_observer(on_click)
            .add_observer(on_modal_closed)
            .add_observer(keep_in_modal)
            .add_systems(PreUpdate, on_gamepad.after(bevy::input::InputSystems))
            .add_systems(
                PostUpdate,
                (
                    (enter_modals, show_ring).chain().before(UiSystems::Prepare),
                    reveal.after(UiSystems::PostLayout),
                ),
            );
    }
}

#[derive(bevy::ecs::system::SystemParam)]
struct Navigator<'w, 's> {
    commands: Commands<'w, 's>,
    focus: ResMut<'w, InputFocus>,
    visible: ResMut<'w, InputFocusVisible>,
    order: TabNavigation<'w, 's>,
    indices: Query<'w, 's, &'static TabIndex>,
    widgets: Query<
        'w,
        's,
        (
            Entity,
            &'static ComputedNode,
            &'static UiGlobalTransform,
            &'static InheritedVisibility,
        ),
        With<TabIndex>,
    >,
    areas: Query<'w, 's, (&'static ComputedNode, &'static UiGlobalTransform), With<ScrollArea>>,
    groups: Query<'w, 's, &'static TabGroup>,
    parents: Query<'w, 's, &'static ChildOf>,
    window: Query<'w, 's, Entity, With<PrimaryWindow>>,
}

fn rect(node: &ComputedNode, transform: &UiGlobalTransform) -> Rect {
    Rect::from_center_size(transform.translation, node.size)
}

impl Navigator<'_, '_> {
    /// The focused widget; the window, which has the focus at startup, is none.
    fn current(&self) -> Option<Entity> {
        self.focus.get().filter(|&e| self.widgets.contains(e))
    }

    fn go(&mut self, to: Entity) {
        self.focus.set(to, FocusCause::Navigated);
        self.visible.0 = true;
    }

    fn scope(&self, e: Entity) -> Option<Entity> {
        self.parents
            .iter_ancestors(e)
            .find(|&a| self.groups.get(a).is_ok_and(|g| g.modal))
    }

    fn scroll_area(&self, e: Entity) -> Option<Entity> {
        self.parents
            .iter_ancestors(e)
            .find(|&a| self.areas.contains(a))
    }

    /// Tab from a widget that is out of the Tab order (a list item) goes on from
    /// the one it is in; Bevy would start over at the first widget.
    fn leave_list(&mut self) {
        let tabbable = |&e: &Entity| self.indices.get(e).is_ok_and(|i| i.0 >= 0);
        if let Some(from) = self.current().filter(|e| !tabbable(e))
            && let Some(outer) = self.parents.iter_ancestors(from).find(tabbable)
        {
            self.focus.set(outer, FocusCause::Navigated);
        }
    }

    fn tab(&mut self, action: NavAction) {
        self.leave_list();
        if let Ok(to) = self.order.navigate(&self.focus, action) {
            self.go(to);
        }
    }

    fn step(&mut self, direction: CompassOctant) {
        let Some(from) = self.current() else {
            // Nothing to be relative to: start where Tab would.
            if let Ok(first) = self.order.navigate_internal(None, NavAction::First, None) {
                self.go(first);
            }
            return;
        };
        let Ok((_, node, transform, _)) = self.widgets.get(from) else {
            return;
        };
        let origin = rect(node, transform);
        let (scope, area) = (self.scope(from), self.scroll_area(from));
        let mut inside: Option<(Rect, Entity)> = None;
        let mut candidates = Vec::new();
        for (e, node, transform, visible) in &self.widgets {
            // What the origin is in (its list) surrounds it: not a neighbour.
            if e == from
                || !visible.get()
                || node.is_empty()
                || self.scope(e) != scope
                || self.parents.iter_ancestors(from).any(|a| a == e)
            {
                continue;
            }
            let r = rect(node, transform);
            // Scrolled out of view: only reachable from within the same area.
            let e_area = self.scroll_area(e);
            if e_area != area
                && let Some((n, t)) = e_area.and_then(|a| self.areas.get(a).ok())
                && rect(n, t).intersect(r).is_empty()
            {
                continue;
            }
            if self.parents.iter_ancestors(e).any(|a| a == from) {
                let first = |a: Rect, b: Rect| (a.min.y, a.min.x) < (b.min.y, b.min.x);
                if origin.contains(r.center()) && inside.is_none_or(|(b, _)| first(r, b)) {
                    inside = Some((r, e));
                }
                continue;
            }
            candidates.push(FocusableArea {
                entity: e,
                position: r.center(),
                size: r.size(),
            });
        }
        // Not to a list but straight to the item in it that is nearest.
        let holders: Vec<Entity> = candidates
            .iter()
            .flat_map(|c| self.parents.iter_ancestors(c.entity))
            .collect();
        candidates.retain(|c| !holders.contains(&c.entity));
        // From a widget that holds others, any direction goes into it.
        let to = inside.map(|(_, e)| e).or_else(|| {
            let origin = FocusableArea {
                entity: from,
                position: origin.center(),
                size: origin.size(),
            };
            find_best_candidate(
                &origin,
                direction,
                &candidates,
                &AutoNavigationConfig::default(),
            )
        });
        if let Some(to) = to {
            self.go(to);
        }
    }

    fn activate(&mut self) {
        if let Some(entity) = self.current() {
            self.commands.trigger(Activate { entity });
        }
    }

    fn dismiss(&mut self) {
        if let Some(entity) = self.current().or(self.window.single().ok()) {
            self.commands.trigger(Dismiss { entity });
        }
    }
}

/// Bevy's Tab handler sits on the window, so this runs before it.
fn before_tab(key: On<FocusedInput<KeyboardInput>>, mut nav: Navigator) {
    if key.input.key_code == KeyCode::Tab
        && key.input.state.is_pressed()
        && nav.focus.get() == Some(key.focused_entity)
    {
        nav.leave_list();
    }
}

/// The key has bubbled from the focused widget to the window: nobody took it.
fn on_key(key: On<FocusedInput<KeyboardInput>>, mut nav: Navigator) {
    if !key.input.state.is_pressed() || !nav.window.contains(key.focused_entity) {
        return;
    }
    match key.input.logical_key {
        Key::ArrowUp => nav.step(CompassOctant::North),
        Key::ArrowDown => nav.step(CompassOctant::South),
        Key::ArrowLeft => nav.step(CompassOctant::West),
        Key::ArrowRight => nav.step(CompassOctant::East),
        Key::Enter | Key::Space if !key.input.repeat => nav.activate(),
        Key::Escape if !key.input.repeat => nav.dismiss(),
        _ => {}
    }
}

fn on_gamepad(pads: Query<&Gamepad>, mut nav: Navigator) {
    for pad in &pads {
        for (button, direction) in [
            (GamepadButton::DPadUp, CompassOctant::North),
            (GamepadButton::DPadDown, CompassOctant::South),
            (GamepadButton::DPadLeft, CompassOctant::West),
            (GamepadButton::DPadRight, CompassOctant::East),
        ] {
            if pad.just_pressed(button) {
                nav.step(direction);
            }
        }
        if pad.just_pressed(GamepadButton::RightTrigger) {
            nav.tab(NavAction::Next);
        }
        if pad.just_pressed(GamepadButton::LeftTrigger) {
            nav.tab(NavAction::Previous);
        }
        if pad.just_pressed(GamepadButton::South) {
            nav.activate();
        }
        if pad.just_pressed(GamepadButton::East) {
            nav.dismiss();
        }
    }
}

/// A click activates the innermost widget under it, unless it ended a drag that
/// scrolled, or the widget is a text field, where it places the caret.
fn on_click(
    mut click: On<Pointer<Click>>,
    mut commands: Commands,
    widgets: Query<Has<EditableText>, With<TabIndex>>,
    dragged: Res<DragScrolled>,
) {
    let Ok(text) = widgets.get(click.entity) else {
        return;
    };
    click.propagate(false);
    if click.event.button == PointerButton::Primary && !text && !dragged.0 {
        commands.trigger(Activate {
            entity: click.entity,
        });
    }
}

/// A click on nothing in particular clears the focus, but a modal group keeps it:
/// with none, Tab and the arrows would find no way back in.
fn keep_in_modal(mut acquire: On<AcquireFocus>, groups: Query<&TabGroup>) {
    if groups.get(acquire.focused_entity).is_ok_and(|g| g.modal) {
        acquire.propagate(false);
    }
}

fn enter_modals(
    mut commands: Commands,
    opened: Query<(Entity, &TabGroup), Added<TabGroup>>,
    tab: TabNavigation,
    mut focus: ResMut<InputFocus>,
) {
    for (group, _) in opened.iter().filter(|(_, g)| g.modal) {
        commands.entity(group).insert(ReturnFocus(focus.get()));
        if let Ok(first) = tab.initialize(group, NavAction::First) {
            focus.set(first, FocusCause::Navigated);
        }
    }
}

fn on_modal_closed(
    closed: On<Remove, ReturnFocus>,
    before: Query<&ReturnFocus>,
    exists: Query<()>,
    mut focus: ResMut<InputFocus>,
) {
    if let Ok(&ReturnFocus(before)) = before.get(closed.entity) {
        match before.filter(|&e| exists.contains(e)) {
            Some(e) => focus.set(e, FocusCause::Navigated),
            None => focus.clear(),
        }
    }
}

/// The ring is drawn for the keyboard and gamepad, which need it, and on a text
/// field always, where it says where typing goes.
fn show_ring(
    focus: Res<InputFocus>,
    visible: Res<InputFocusVisible>,
    mut styles: Query<(Entity, &mut Style, Has<EditableText>)>,
) {
    for (e, mut style, text) in &mut styles {
        let focused = focus.get() == Some(e) && (visible.0 || text);
        if style.focused != focused {
            style.focused = focused;
        }
    }
}

/// Scrolls every area around a newly focused widget just enough to show it. The
/// offset applies at the next layout.
fn reveal(
    focus: Res<InputFocus>,
    visible: Res<InputFocusVisible>,
    nodes: Query<(&ComputedNode, &UiGlobalTransform)>,
    mut areas: Query<(&Node, &mut ScrollPosition), With<ScrollArea>>,
    parents: Query<&ChildOf>,
) {
    if !focus.is_changed() || !visible.0 {
        return;
    }
    let Some((widget, (node, transform))) = focus.get().and_then(|e| Some((e, nodes.get(e).ok()?)))
    else {
        return;
    };
    let mut target = rect(node, transform);
    let scale = node.inverse_scale_factor;
    for area in parents.iter_ancestors(widget) {
        let (Ok((n, t)), Ok((layout, mut position))) = (nodes.get(area), areas.get_mut(area))
        else {
            continue;
        };
        let view = rect(n, t);
        // Past the far edge by this much, else before the near edge by that much.
        let by = (target.max - view.max).max(Vec2::ZERO);
        let by = by.min((target.min - view.min).max(Vec2::ZERO))
            + (target.min - view.min).min(Vec2::ZERO);
        let scrolls = |a: OverflowAxis| f32::from(u8::from(a == OverflowAxis::Scroll));
        let by = by * Vec2::new(scrolls(layout.overflow.x), scrolls(layout.overflow.y));
        if by != Vec2::ZERO {
            position.0 = (position.0 + by * scale).max(Vec2::ZERO);
            // Where it will be, for the areas further out.
            target = Rect::from_center_size(target.center() - by, target.size());
        }
    }
}
