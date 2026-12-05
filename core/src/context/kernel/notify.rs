//! Notifications in the kernel (spec 06.9, 17.5): `NOTIFY` and `NOTIFY_WITHDRAW` become
//! platform requests on Windows; a click comes back as `NOTIFICATION_ACTIVATED` (spec 08).
//! Elsewhere both report `UNSUPPORTED_ON_PLATFORM` (info) once their input is checked.

use std::collections::VecDeque;

use super::services::notification_spec;
use super::{D, Diagnostic, Kernel, diag};
use crate::context::events::Event;
use crate::parser::{Batch, Record};
use crate::platform::WindowOp;
use crate::platform::services::ServiceOp;
use crate::platform::shell::Icon;
use crate::schema::enums::platform;
use crate::schema::event_type;

/// Notifications whose clicks the kernel passes on; the oldest is forgotten beyond this.
const MAX_LIVE: usize = 1024;

/// What the kernel knows of the app's notifications.
#[derive(Clone, Debug, Default)]
pub(super) struct Notifications {
    /// The app's `app_id`: its `AppUserModelID` on Windows (spec 28).
    app_id: String,
    /// Shown and not withdrawn, the oldest first.
    live: VecDeque<u32>,
    /// The balloon fallback was reported.
    fallback_reported: bool,
}

impl Kernel {
    /// The app's `app_id` (`strata_init`), which names its notifications (spec 28).
    pub fn set_app_id(&mut self, app_id: &str) {
        app_id.clone_into(&mut self.notify.app_id);
    }

    /// Whether this platform shows notifications (Windows today).
    fn notifications_supported(&self) -> bool {
        self.info.platform == platform::WINDOWS
    }

    /// The notification ID of `r`: never 0 (spec 05.2).
    fn notification_id(r: &Record, what: &str) -> Result<u32, Diagnostic> {
        if r.node == 0 {
            return Err(diag(
                D::InvalidValue,
                0,
                format!("{what}: notification ID 0 is invalid (spec 05.2)"),
            ));
        }
        Ok(r.node)
    }

    /// `NOTIFY` (spec 06.9): notification ID in `node`, `NotificationSpec` in `v`. The same ID
    /// again replaces the notification.
    pub(super) fn notify(
        &mut self,
        batch: &Batch,
        r: Record,
    ) -> Result<Option<Diagnostic>, Diagnostic> {
        let id = Self::notification_id(&r, "NOTIFY")?;
        let entry = batch
            .data(r.data_ref())
            .map_err(|_| diag(D::DataOutOfRange, id, "NOTIFY: spec outside the data area"))?;
        let (mut spec, icon) = notification_spec(entry, batch.data_area())
            .map_err(|(code, m)| diag(code, id, format!("NOTIFY: {m}")))?;
        if !self.notifications_supported() {
            return Ok(Some(Self::service_unsupported(&r, "NOTIFY")));
        }
        // an icon that is no decoded image shows the app's own
        spec.icon = (icon != 0)
            .then(|| self.resource_image(icon))
            .flatten()
            .map(|img| Icon {
                id: img.id,
                width: img.width,
                height: img.height,
                pixels: std::sync::Arc::clone(&img.pixels),
            });
        self.notify.live.retain(|n| *n != id);
        if self.notify.live.len() >= MAX_LIVE {
            self.notify.live.pop_front();
        }
        self.notify.live.push_back(id);
        self.ops.push(WindowOp::Service(ServiceOp::Notify(
            id,
            self.notify.app_id.clone(),
            spec,
        )));
        Ok(None)
    }

    /// `NOTIFY_WITHDRAW` (spec 06.9): removes the notification; an ID not shown (any more) is
    /// no error, the user may have dismissed it.
    pub(super) fn notify_withdraw(&mut self, r: Record) -> Result<Option<Diagnostic>, Diagnostic> {
        let id = Self::notification_id(&r, "NOTIFY_WITHDRAW")?;
        if !self.notifications_supported() {
            return Ok(Some(Self::service_unsupported(&r, "NOTIFY_WITHDRAW")));
        }
        self.notify.live.retain(|n| *n != id);
        self.ops
            .push(WindowOp::Service(ServiceOp::NotifyWithdraw(id)));
        Ok(None)
    }

    /// The user clicked notification `id` (spec 08 `NOTIFICATION_ACTIVATED`): the action's
    /// index, or `u32::MAX` for the notification itself. Withdrawn ones stay silent.
    pub(super) fn notification_activated(&mut self, id: u32, action: u32) {
        let Some(at) = self.notify.live.iter().position(|n| *n == id) else {
            return;
        };
        // a click ends the notification
        self.notify.live.remove(at);
        let mut e = Event::new(event_type::NOTIFICATION_ACTIVATED);
        e.node = id;
        e.a = action;
        self.events.push(e);
    }

    /// The platform showed a notification as a shell balloon: reported once per context.
    pub(super) fn notification_fallback(&mut self) {
        if std::mem::replace(&mut self.notify.fallback_reported, true) {
            return;
        }
        self.push_load_diag(&diag(
            D::UnsupportedOnPlatform,
            0,
            format!(
                "NOTIFY: no toast could be shown for app_id \"{}\" (not a registered \
                 AppUserModelID, spec 28, or the system refused it), so notifications show as \
                 shell balloons without actions",
                self.notify.app_id
            ),
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::super::services::notification_spec;
    use super::*;
    use crate::parser::formats::encode_string_list;
    use crate::platform::{PlatformEvent, PlatformInfo};
    use crate::schema::{DiagnosticCode, enums, opcode};
    use crate::testing::{Buf, Ev, decode};

    /// A `NotificationSpec` in `b`'s data area with these texts, flags and actions.
    fn spec_ref(b: &mut Buf, title: impl AsRef<[u8]>, flags: u32, actions: &[&str]) -> [u32; 2] {
        let t = b.data(title.as_ref());
        let body = b.data(b"Body");
        let owned: Vec<String> = actions.iter().map(|s| (*s).to_owned()).collect();
        let list = if actions.is_empty() {
            [0, 0]
        } else {
            b.data(&encode_string_list(&owned))
        };
        let tag = b.data(b"mail");
        let mut entry = Vec::new();
        for w in [
            t[0], t[1], body[0], body[1], 0, flags, list[0], list[1], tag[0], tag[1],
        ] {
            entry.extend(w.to_le_bytes());
        }
        b.data(&entry)
    }

    fn windows_kernel() -> Kernel {
        let mut k = Kernel::new(
            PlatformInfo {
                platform: platform::WINDOWS,
                features: 0,
                monitors: false,
            },
            enums::renderer::SOFTWARE,
        );
        k.set_app_id("dev.strata.tests");
        k
    }

    fn run(k: &mut Kernel, b: &Buf) -> Vec<Ev> {
        k.apply(&Batch::new(&b.bytes()).unwrap());
        let mut out = vec![0u8; 1 << 16];
        let written = k.write_events(&mut out).unwrap();
        decode(&out[..written.bytes]).1
    }

    fn notify_ops(k: &mut Kernel) -> Vec<ServiceOp> {
        k.take_platform_ops()
            .into_iter()
            .filter_map(|op| match op {
                WindowOp::Service(s @ (ServiceOp::Notify(..) | ServiceOp::NotifyWithdraw(_))) => {
                    Some(s)
                }
                _ => None,
            })
            .collect()
    }

    /// (type, node, a, b) of the events that are no `BATCH_APPLIED`.
    fn seen(events: &[Ev]) -> Vec<(u16, u32, u32, u32)> {
        events
            .iter()
            .filter(|e| e.ty != event_type::BATCH_APPLIED)
            .map(|e| (e.ty, e.node, e.a, e.b))
            .collect()
    }

    #[test]
    fn notification_specs_decode_within_limits() {
        let mut b = Buf::new(1);
        let [o, l] = spec_ref(&mut b, "Saved", 3, &["Open", "Later"]);
        let bytes = b.bytes();
        let batch = Batch::new(&bytes).unwrap();
        let area = batch.data_area();
        let entry = &area[o as usize..(o + l) as usize];
        let (spec, icon) = notification_spec(entry, area).unwrap();
        assert_eq!(icon, 0);
        assert_eq!((spec.title.as_str(), spec.body.as_str()), ("Saved", "Body"));
        assert!(spec.silent && spec.sticky);
        assert_eq!(spec.actions, ["Open", "Later"]);
        assert_eq!(spec.tag, "mail");
        // short, outside the area
        assert_eq!(
            notification_spec(&entry[..36], area).map_err(|e| e.0),
            Err(DiagnosticCode::MalformedData)
        );
        let mut far = entry.to_vec();
        far[0..4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(
            notification_spec(&far, area).map_err(|e| e.0),
            Err(DiagnosticCode::DataOutOfRange)
        );
        let mut b = Buf::new(2);
        let [o, l] = spec_ref(&mut b, "\u{FFFD}", 0, &["1", "2", "3", "4"]);
        let bytes = b.bytes();
        let batch = Batch::new(&bytes).unwrap();
        let area = batch.data_area();
        let entry = &area[o as usize..(o + l) as usize];
        assert_eq!(
            notification_spec(entry, area).map_err(|e| e.0),
            Err(DiagnosticCode::LimitExceeded)
        );
        // a text that is no UTF-8, a text longer than 64 KiB
        for (title, code) in [
            (vec![0xFF], DiagnosticCode::MalformedData),
            (vec![b'x'; (64 << 10) + 1], DiagnosticCode::LimitExceeded),
        ] {
            let mut b = Buf::new(3);
            let [o, l] = spec_ref(&mut b, title, 0, &[]);
            let bytes = b.bytes();
            let batch = Batch::new(&bytes).unwrap();
            let area = batch.data_area();
            let entry = &area[o as usize..(o + l) as usize];
            assert_eq!(notification_spec(entry, area).map_err(|e| e.0), Err(code));
        }
    }

    #[test]
    fn notify_goes_to_the_platform_and_clicks_come_back() {
        let mut k = windows_kernel();
        let mut b = Buf::new(1);
        let [o, l] = spec_ref(&mut b, "Saved", 0, &["Open"]);
        b.rec(opcode::NOTIFY, 0, 7, 0, 0, [o, l, 0, 0]);
        b.rec(opcode::NOTIFY, 0, 0, 0, 0, [o, l, 0, 0]);
        let events = run(&mut k, &b);
        assert_eq!(
            seen(&events),
            [(
                event_type::DIAGNOSTIC,
                0,
                1,
                DiagnosticCode::InvalidValue as u32
            )]
        );
        let ops = notify_ops(&mut k);
        let [ServiceOp::Notify(7, app_id, spec)] = ops.as_slice() else {
            panic!("one notification, got {ops:?}");
        };
        assert_eq!(app_id, "dev.strata.tests");
        assert_eq!(spec.actions, ["Open"]);
        // the action and the notification itself; a second click and unknown IDs are silent
        k.platform_event(PlatformEvent::NotificationActivated { id: 7, action: 0 });
        k.platform_event(PlatformEvent::NotificationActivated { id: 7, action: 0 });
        k.platform_event(PlatformEvent::NotificationActivated { id: 9, action: 0 });
        // the fallback is reported once
        k.platform_event(PlatformEvent::NotificationFallback);
        k.platform_event(PlatformEvent::NotificationFallback);
        let events = run(&mut k, &Buf::new(2));
        assert_eq!(
            seen(&events),
            [
                (event_type::NOTIFICATION_ACTIVATED, 7, 0, 0),
                (
                    event_type::DIAGNOSTIC,
                    0,
                    0,
                    DiagnosticCode::UnsupportedOnPlatform as u32
                ),
            ]
        );
        // withdrawn: removed on the platform, and a late click stays silent
        let mut b = Buf::new(3);
        let [o, l] = spec_ref(&mut b, "Again", 0, &[]);
        b.rec(opcode::NOTIFY, 0, 8, 0, 0, [o, l, 0, 0]);
        b.rec(opcode::NOTIFY_WITHDRAW, 0, 8, 0, 0, [0; 4]);
        b.rec(opcode::NOTIFY_WITHDRAW, 0, 0, 0, 0, [0; 4]);
        let events = run(&mut k, &b);
        assert_eq!(
            seen(&events),
            [(
                event_type::DIAGNOSTIC,
                0,
                2,
                DiagnosticCode::InvalidValue as u32
            )]
        );
        assert!(matches!(
            notify_ops(&mut k).as_slice(),
            [ServiceOp::Notify(8, ..), ServiceOp::NotifyWithdraw(8)]
        ));
        k.platform_event(PlatformEvent::NotificationActivated {
            id: 8,
            action: u32::MAX,
        });
        assert!(seen(&run(&mut k, &Buf::new(4))).is_empty());
    }

    #[test]
    fn headless_checks_notifications_and_reports_them_unsupported() {
        let mut k = Kernel::new(
            crate::platform::headless().info(),
            enums::renderer::SOFTWARE,
        );
        let mut b = Buf::new(1);
        let [o, l] = spec_ref(&mut b, "Saved", 0, &[]);
        b.rec(opcode::NOTIFY, 0, 7, 0, 0, [o, l, 0, 0]);
        b.rec(opcode::NOTIFY, 0, 7, 0, 0, [0; 4]);
        b.rec(opcode::NOTIFY_WITHDRAW, 0, 7, 0, 0, [0; 4]);
        let events = run(&mut k, &b);
        let codes: Vec<(u32, u32)> = events
            .iter()
            .filter(|e| e.ty == event_type::DIAGNOSTIC)
            .map(|e| (e.a, e.b))
            .collect();
        assert_eq!(
            codes,
            [
                (0, DiagnosticCode::UnsupportedOnPlatform as u32),
                (1, DiagnosticCode::MalformedData as u32),
                (2, DiagnosticCode::UnsupportedOnPlatform as u32),
            ]
        );
        assert!(notify_ops(&mut k).is_empty());
    }
}
