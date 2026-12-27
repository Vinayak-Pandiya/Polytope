//! Virtualized list and grid -- `PLAN.md` G2, `SPEC.md` section 13: only visible
//! rows are instantiated.
//!
//! A [`VirtualGrid`] is a vertical [`ScrollArea`] over `len` items of one fixed
//! size, `columns` to a row (one column is a list). It owns a pool of item
//! entities just large enough for the view plus `overscan` rows, and moves them as
//! the view moves. The widget knows no data: each time an entity comes to stand for
//! another index it triggers [`Bind`] on the grid, and whoever spawned the grid
//! observes that and fills the entity in.
//!
//! An item that stays in view keeps its entity, so scrolling by a row binds one
//! row, and focus or a hover state on a visible item survives it. Writing to the
//! `VirtualGrid` (another `len`, or just marking it changed because the data did)
//! binds every visible item again.
//!
//! A bound entity comes as the last binding left it: replace what you put there,
//! children included.
//!
//! shortcut: items have one size; variable sizes need a prefix-sum of extents, when
//! a screen wants them.

use bevy::input_focus::{FocusCause, InputFocus};
use bevy::prelude::*;
use bevy::ui::{ScrollPosition, UiSystems};

use crate::scroll::ScrollArea;

/// See the module docs. Goes on a [`Node`] with a height the content does not
/// decide; the plugin sets its overflow and direction.
#[derive(Component, Clone, PartialEq, Debug)]
#[require(ScrollArea)]
pub struct VirtualGrid {
    pub len: usize,
    /// Items per row; 0 is taken as 1.
    pub columns: usize,
    /// The size of one item, gaps included, in logical pixels.
    pub item: Vec2,
    /// Rows kept ready beyond each end of the view.
    pub overscan: usize,
}

/// On a pooled entity: the item it stands for now.
#[derive(Component, Clone, Copy, PartialEq, Eq, Debug)]
pub struct ItemIndex(pub usize);

/// Triggered on the grid: fill `item` in as number `index`.
#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct Bind {
    #[event_target]
    pub grid: Entity,
    pub item: Entity,
    pub index: usize,
}

/// The node that is as tall as all the rows, and the pooled items in it.
#[derive(Component, Debug)]
struct Pool {
    content: Entity,
    items: Vec<Entity>,
}

#[derive(Default)]
pub struct VirtualGridPlugin;

impl Plugin for VirtualGridPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            PostUpdate,
            (set_up, recycle).chain().before(UiSystems::Prepare),
        );
    }
}

fn set_up(mut commands: Commands, mut grids: Query<(Entity, &mut Node), Added<VirtualGrid>>) {
    for (grid, mut node) in &mut grids {
        node.overflow = Overflow::scroll_y();
        node.flex_direction = FlexDirection::Column;
        let content = commands.spawn((Node::default(), ChildOf(grid))).id();
        commands.entity(grid).insert(Pool {
            content,
            items: Vec::new(),
        });
    }
}

/// `(first item, items)` to keep instantiated for a view `height` tall at `offset`.
fn window(grid: &VirtualGrid, height: f32, offset: f32) -> (usize, usize) {
    let columns = grid.columns.max(1);
    let rows = grid.len.div_ceil(columns);
    // One more than fit, for the two cut off at the ends.
    let shown = (height / grid.item.y).ceil().max(0.0) as usize + 1 + 2 * grid.overscan;
    let shown = shown.min(rows);
    let first = (offset / grid.item.y).max(0.0) as usize;
    let first = first.saturating_sub(grid.overscan).min(rows - shown);
    (first * columns, shown * columns)
}

type Grids<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        Ref<'static, VirtualGrid>,
        &'static ComputedNode,
        &'static ScrollPosition,
        &'static mut Pool,
    ),
>;

/// Uses the last layout's height: after a resize the pool is right one frame later.
fn recycle(
    mut commands: Commands,
    mut grids: Grids,
    mut nodes: Query<&mut Node>,
    indices: Query<&ItemIndex>,
    mut focus: ResMut<InputFocus>,
) {
    for (entity, grid, computed, position, mut pool) in &mut grids {
        if grid.item.min_element() <= 0.0 {
            continue;
        }
        let columns = grid.columns.max(1);
        let height = computed.size.y * computed.inverse_scale_factor;
        let (first, count) = window(&grid, height, position.y);
        if grid.is_changed()
            && let Ok(mut content) = nodes.get_mut(pool.content)
        {
            content.width = px(grid.item.x * columns as f32);
            content.height = px(grid.item.y * grid.len.div_ceil(columns) as f32);
            content.flex_shrink = 0.0;
        }
        let kept = count.min(pool.items.len());
        for extra in pool.items.drain(kept..) {
            commands.entity(extra).despawn();
        }
        let content = pool.content;
        while pool.items.len() < count {
            pool.items.push(commands.spawn(ChildOf(content)).id());
        }
        for (slot, &item) in pool.items.iter().enumerate() {
            // The one index in `first..first + count` that this slot stands for:
            // it changes only when that index leaves the window.
            let index = first + (slot + count - first % count) % count;
            if !grid.is_changed() && indices.get(item) == Ok(&ItemIndex(index)) {
                continue;
            }
            // Scrolled away with the focus on it: the list has it now, not
            // whichever item this entity becomes.
            if focus.get() == Some(item) && indices.get(item) != Ok(&ItemIndex(index)) {
                focus.set(entity, FocusCause::Navigated);
            }
            let there = index < grid.len;
            commands.entity(item).insert((
                ItemIndex(index),
                Node {
                    // The last row may be short.
                    display: if there { Display::Flex } else { Display::None },
                    position_type: PositionType::Absolute,
                    left: px((index % columns) as f32 * grid.item.x),
                    top: px((index / columns) as f32 * grid.item.y),
                    width: px(grid.item.x),
                    height: px(grid.item.y),
                    ..default()
                },
            ));
            if there {
                commands.trigger(Bind {
                    grid: entity,
                    item,
                    index,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_covers_the_view_and_never_leaves_the_items() {
        let grid = |len, columns, overscan| VirtualGrid {
            len,
            columns,
            item: Vec2::new(50.0, 20.0),
            overscan,
        };
        // 100 tall: 5 rows fit, 6 can be partly seen.
        assert_eq!(window(&grid(1000, 1, 0), 100.0, 0.0), (0, 6));
        assert_eq!(window(&grid(1000, 1, 0), 100.0, 19.0), (0, 6));
        assert_eq!(window(&grid(1000, 1, 0), 100.0, 20.0), (1, 6));
        assert_eq!(window(&grid(1000, 1, 2), 100.0, 200.0), (8, 10));
        assert_eq!(window(&grid(1000, 1, 2), 100.0, 1e9), (990, 10));
        assert_eq!(window(&grid(1000, 7, 0), 100.0, 40.0), (14, 42));
        // Fewer items than fit, none, and a view not laid out yet.
        assert_eq!(window(&grid(3, 1, 2), 100.0, 0.0), (0, 3));
        assert_eq!(window(&grid(0, 4, 2), 100.0, 0.0), (0, 0));
        assert_eq!(window(&grid(1000, 1, 0), 0.0, 0.0), (0, 1));
    }
}
