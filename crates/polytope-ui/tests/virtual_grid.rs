//! `PLAN.md` G2 acceptance: 10,000 items, only the visible rows instantiated.

mod common;

use std::collections::BTreeMap;

use bevy::input::mouse::MouseScrollUnit::Pixel;
use bevy::prelude::*;
use common::Ui;
use polytope_ui::scroll::ScrollPlugin;
use polytope_ui::virtual_grid::*;

/// What the observer below wrote, and how often.
#[derive(Component, PartialEq, Debug)]
struct Label(usize);
#[derive(Resource, Default)]
struct Binds(usize);

/// A 200 x 100 view of `len` items of 50 x 20 in the corner of the window.
fn grid(len: usize, columns: usize) -> (Ui, Entity) {
    let mut ui = Ui::new((ScrollPlugin, VirtualGridPlugin));
    ui.app.init_resource::<Binds>();
    let grid = ui
        .app
        .world_mut()
        .spawn((
            Node {
                width: px(200),
                height: px(100),
                ..default()
            },
            VirtualGrid {
                len,
                columns,
                item: Vec2::new(50.0, 20.0),
                overscan: 2,
            },
        ))
        .observe(
            |bind: On<Bind>, mut commands: Commands, mut binds: ResMut<Binds>| {
                binds.0 += 1;
                commands.entity(bind.item).insert(Label(bind.index));
            },
        )
        .id();
    ui.settle();
    ui.move_to(10.0, 10.0);
    (ui, grid)
}

/// Index -> entity of every shown item, checked: bound to its index, and laid out
/// where that index belongs.
fn shown(ui: &mut Ui, columns: usize) -> BTreeMap<usize, Entity> {
    let w = ui.app.world_mut();
    let mut q = w.query::<(Entity, &ItemIndex, &Node, Option<&Label>)>();
    q.iter(w)
        .filter(|(_, _, n, _)| n.display != Display::None)
        .map(|(e, i, n, label)| {
            assert_eq!(label, Some(&Label(i.0)));
            assert_eq!(n.left, px((i.0 % columns) as f32 * 50.0));
            assert_eq!(n.top, px((i.0 / columns) as f32 * 20.0));
            (i.0, e)
        })
        .collect()
}

fn range(items: &BTreeMap<usize, Entity>) -> (usize, usize, usize) {
    let first = *items.keys().next().unwrap();
    let last = *items.keys().last().unwrap();
    (first, last, items.len())
}

#[test]
fn ten_thousand_items_cost_only_the_visible_rows() {
    let entities = |ui: &mut Ui| {
        ui.app
            .world_mut()
            .query::<&Node>()
            .iter(ui.app.world())
            .count()
    };
    let (mut small, _) = grid(10, 1);
    let (mut ui, g) = grid(10_000, 1);
    // 5 rows fit, 6 can show, 2 more each side.
    assert_eq!(range(&shown(&mut ui, 1)), (0, 9, 10));
    let count = entities(&mut ui);
    assert_eq!(count, entities(&mut small), "the same as for 10 items");

    // All the way down in jumps, then the very end.
    for _ in 0..50 {
        ui.wheel(Pixel, 0.0, -3777.0);
        assert_eq!(entities(&mut ui), count);
        let (first, last, n) = range(&shown(&mut ui, 1));
        let top = ui.app.world().get::<ScrollPosition>(g).unwrap().y / 20.0;
        assert!(
            first as f32 <= top && last as f32 >= top + 4.0,
            "{first}..={last} at {top}"
        );
        assert_eq!(n, 10);
    }
    ui.wheel(Pixel, 0.0, -1e7);
    assert_eq!(
        ui.app.world().get::<ScrollPosition>(g).unwrap().y,
        199_900.0
    );
    assert_eq!(range(&shown(&mut ui, 1)), (9990, 9999, 10));
    assert_eq!(entities(&mut ui), count);
}

#[test]
fn an_item_that_stays_in_view_keeps_its_entity_and_is_not_bound_again() {
    let (mut ui, _) = grid(10_000, 1);
    ui.wheel(Pixel, 0.0, -200.0);
    let before = shown(&mut ui, 1);
    let binds = ui.app.world().resource::<Binds>().0;
    ui.wheel(Pixel, 0.0, -20.0);
    let after = shown(&mut ui, 1);
    assert_eq!(range(&after), (9, 18, 10));
    let kept = after
        .iter()
        .filter(|(i, e)| before.get(i) == Some(e))
        .count();
    assert_eq!(kept, 9);
    assert_eq!(ui.app.world().resource::<Binds>().0, binds + 1);
    // Standing still binds nothing.
    ui.settle();
    assert_eq!(ui.app.world().resource::<Binds>().0, binds + 1);
}

#[test]
fn a_grid_fills_rows_and_its_last_one_may_be_short() {
    let (mut ui, _) = grid(1002, 4);
    assert_eq!(range(&shown(&mut ui, 4)), (0, 39, 40));
    ui.wheel(Pixel, 0.0, -1e6);
    // 251 rows, the last with two items.
    assert_eq!(range(&shown(&mut ui, 4)), (964, 1001, 38));
}

/// The data changed: every visible item is bound again; a shorter list drops what
/// is gone and a longer one grows back.
#[test]
fn writing_to_the_grid_rebinds_and_resizes() {
    let (mut ui, g) = grid(10_000, 1);
    ui.wheel(Pixel, 0.0, -1e7);
    let binds = ui.app.world().resource::<Binds>().0;
    let set = |ui: &mut Ui, len| {
        ui.app.world_mut().get_mut::<VirtualGrid>(g).unwrap().len = len;
        ui.settle();
    };
    set(&mut ui, 10_000);
    assert_eq!(ui.app.world().resource::<Binds>().0, binds + 10);
    set(&mut ui, 3);
    assert_eq!(range(&shown(&mut ui, 1)), (0, 2, 3));
    set(&mut ui, 0);
    assert!(shown(&mut ui, 1).is_empty());
    set(&mut ui, 500);
    assert_eq!(shown(&mut ui, 1).len(), 10);
}
