//! Devices (spec 40 F11): the startup disk ("Macintosh HD" at `/`, no
//! eject button), every local mounted volume (USB sticks, external disks,
//! disk images) with its ⏏ button and Open / Eject menu, then the rows
//! other areas add (Android phones, see `extra.rs`).

use gpui::{
    div, App, Context, Entity, EventEmitter, IntoElement, ParentElement, Render, SharedString,
    Styled, Window,
};
use nf_core::volumes::Volume;

use super::extra::{self, Slot};
use super::item::eject_button;
use super::places::Places;
use super::tree::{rows, RowSpec};
use super::{
    emitter, Emit, SectionContext, SidebarEvent, SidebarItem, SidebarSection, SidebarTarget,
};
use crate::pane::TabLocation;

pub use super::places::boot_volume_name;

pub struct Devices {
    places: Entity<Places>,
    context: SectionContext,
}

impl EventEmitter<SidebarEvent> for Devices {}

impl Devices {
    pub fn new(places: Entity<Places>, cx: &mut Context<Self>) -> Self {
        cx.observe(&places, |_, _, cx| cx.notify()).detach();
        Devices {
            places,
            context: SectionContext::default(),
        }
    }
}

/// A volume row: navigates to the mount point, ⏏ ejects (not the boot
/// disk), right-click offers Open / Eject.
pub(super) fn volume_spec(
    section: &'static str,
    volume: &Volume,
    emit: &Emit,
    cx: &App,
) -> RowSpec {
    let item = SidebarItem {
        id: SharedString::from(format!("{section}-volume-{}", volume.path.display())).into(),
        label: volume.name.clone().into(),
        path: Some(volume.path.clone()),
        glyph: None,
        location: TabLocation::Local(volume.path.clone()),
    };
    let mut spec =
        RowSpec::folder(section, item, volume.path.clone()).with_menu(SidebarTarget::Volume {
            name: volume.name.clone(),
            path: volume.path.clone(),
        });
    if !volume.is_boot && crate::platform::CAPABILITIES.eject {
        let (name, path) = (volume.name.clone(), volume.path.clone());
        let emit = emit.clone();
        let button = eject_button(
            format!("{section}-eject-{}", volume.path.display()),
            &volume.name,
            cx,
            move |_, cx| {
                emit(
                    SidebarEvent::Eject {
                        name: name.clone(),
                        path: path.clone(),
                    },
                    cx,
                )
            },
        );
        spec = spec.with_trailing(Some(button));
    }
    spec
}

impl SidebarSection for Devices {
    fn id(&self) -> &'static str {
        "devices"
    }

    fn title(&self) -> SharedString {
        "Devices".into()
    }

    fn set_context(&mut self, context: &SectionContext, cx: &mut Context<Self>) {
        self.context = context.clone();
        cx.notify();
    }
}

impl Render for Devices {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let emit = emitter(cx);
        let volumes = self.places.read(cx).devices.clone();
        let mut specs: Vec<RowSpec> = volumes
            .iter()
            .map(|v| volume_spec("devices", v, &emit, cx))
            .collect();
        specs.extend(extra::specs(cx, Slot::Devices, "devices"));
        let mut children = Vec::new();
        for spec in specs {
            children.extend(rows(spec, &self.context, &emit, cx, |row| row));
        }
        div().flex().flex_col().gap_px().children(children)
    }
}
