//! Typed compiler overlap controls: independent locals versus coordinated fields.
use std::sync::{Arc, Condvar, Mutex};

pub struct Admission {
    used: Mutex<usize>,
    available: Condvar,
}

impl Admission {
    pub fn new() -> Self {
        Self {
            used: Mutex::new(0),
            available: Condvar::new(),
        }
    }

    pub fn reserve(&self) {
        let used = self.used.lock().expect("valid lock");
        let mut used = self
            .available
            .wait_while(used, |used| *used > 10)
            .expect("valid wait");
        *used += 1;
    }

    pub fn release(&self) {
        *self.used.lock().expect("valid lock") -= 1;
        self.available.notify_all();
    }
}

impl Default for Admission {
    fn default() -> Self {
        Self::new()
    }
}

// Models the bus's check-and-send protected by the same admission flag.
pub struct Bus {
    pub admission: Arc<Mutex<bool>>,
    pub sender: std::sync::mpsc::Sender<u32>,
}

impl Bus {
    pub fn publish(&self, value: u32) -> Result<(), std::sync::mpsc::SendError<u32>> {
        let active = self.admission.lock().expect("valid lock");
        if *active {
            self.sender.send(value)?;
        }
        Ok(())
    }
}

pub fn independent_locals() {
    let _flag: Mutex<bool> = Mutex::new(false); // import: mutex_atomic
    let _count: Mutex<usize> = Mutex::new(0usize); // import: mutex_atomic
    let _narrow: Mutex<u32> = Mutex::new(0u32); // import: mutex_integer
}

pub mod custom {
    pub struct Mutex<T>(pub T);
}
pub type Foreign = custom::Mutex<bool>;
