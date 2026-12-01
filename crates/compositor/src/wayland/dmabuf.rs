#![cfg(target_os = "linux")]
//! linux-dmabuf: app gửi ảnh nằm sẵn trên GPU (chỉ khi chạy trên phần cứng).

use smithay::backend::allocator::dmabuf::Dmabuf;
use smithay::wayland::dmabuf::{DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier};
use smithay::delegate_dmabuf;

use crate::state::Comp;

// ----- dmabuf: app gửi ảnh nằm sẵn trên GPU (chỉ khi chạy trên phần cứng) -----

impl DmabufHandler for Comp {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.dmabuf.as_mut().expect("chỉ có global dmabuf khi chạy trên phần cứng").0
    }

    fn dmabuf_imported(&mut self, _global: &DmabufGlobal, dmabuf: Dmabuf, notifier: ImportNotifier) {
        if self.backend.import_dmabuf(&dmabuf) {
            let _ = notifier.successful::<Comp>();
        } else {
            notifier.failed();
        }
    }
}

delegate_dmabuf!(Comp);
