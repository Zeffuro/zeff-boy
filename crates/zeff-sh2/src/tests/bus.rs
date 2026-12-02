use crate::bus::{Bus, Reply, Request, Width};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TestError {
    Injected,
    UnownedPoll,
    OutsideMemory,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wait {
    pub begin: usize,
    pub polls: usize,
    pub ticks: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestBus {
    pub bytes: Vec<u8>,
    pub begins: Vec<Request>,
    pub polls: Vec<(Request, u64)>,
    pub completed: Vec<Request>,
    pub binding: u64,
    pub wait: Option<Wait>,
    pub fail_begin: Option<usize>,
    pub fail_poll: Option<usize>,
    pub change_token_poll: Option<usize>,
    pub pending: Option<(Request, u64, usize, u32)>,
}

impl Default for TestBus {
    fn default() -> Self {
        Self {
            bytes: vec![0; 0x400],
            begins: Vec::new(),
            polls: Vec::new(),
            completed: Vec::new(),
            binding: 0x51_02,
            wait: None,
            fail_begin: None,
            fail_poll: None,
            change_token_poll: None,
            pending: None,
        }
    }
}

impl TestBus {
    pub fn put_word(&mut self, address: usize, value: u16) {
        self.bytes[address..address + 2].copy_from_slice(&value.to_be_bytes());
    }

    pub fn put_long(&mut self, address: usize, value: u32) {
        self.bytes[address..address + 4].copy_from_slice(&value.to_be_bytes());
    }

    pub fn long(&self, address: usize) -> u32 {
        u32::from_be_bytes(self.bytes[address..address + 4].try_into().unwrap())
    }

    fn finish(&mut self, request: Request) -> Reply<TestError> {
        let start = request.address as usize;
        let Some(end) = start.checked_add(request.width.bytes() as usize) else {
            return Reply::Fault(TestError::OutsideMemory);
        };
        let Some(bytes) = self.bytes.get_mut(start..end) else {
            return Reply::Fault(TestError::OutsideMemory);
        };
        let value = if let Some(value) = request.write {
            let encoded = value.to_be_bytes();
            bytes.copy_from_slice(&encoded[4 - bytes.len()..]);
            0
        } else {
            bytes
                .iter()
                .fold(0, |value, byte| (value << 8) | u32::from(*byte))
        };
        self.completed.push(request);
        Reply::Ready(value)
    }
}

impl Bus for TestBus {
    type Error = TestError;

    fn binding(&self) -> u64 {
        self.binding
    }

    fn begin(&mut self, request: Request) -> Reply<Self::Error> {
        if self.pending.is_some() {
            return Reply::Fault(TestError::UnownedPoll);
        }
        self.begins.push(request);
        if self.fail_begin == Some(self.begins.len()) {
            self.fail_begin = None;
            return Reply::Fault(TestError::Injected);
        }
        if let Some(wait) = self.wait
            && wait.begin == self.begins.len()
        {
            let token = 0x8000 + self.begins.len() as u64;
            self.pending = Some((request, token, wait.polls, wait.ticks));
            return Reply::Pending {
                token,
                wait_ticks: wait.ticks,
            };
        }
        self.finish(request)
    }

    fn poll(&mut self, request: Request, token: u64) -> Reply<Self::Error> {
        self.polls.push((request, token));
        let Some((owned, owned_token, remaining, ticks)) = self.pending else {
            return Reply::Fault(TestError::UnownedPoll);
        };
        if request != owned || token != owned_token {
            return Reply::Fault(TestError::UnownedPoll);
        }
        if self.fail_poll == Some(self.polls.len()) {
            self.fail_poll = None;
            self.pending = None;
            return Reply::Fault(TestError::Injected);
        }
        if self.change_token_poll == Some(self.polls.len()) {
            self.change_token_poll = None;
            return Reply::Pending {
                token: token + 1,
                wait_ticks: ticks,
            };
        }
        if remaining != 0 {
            self.pending = Some((owned, token, remaining - 1, ticks));
            return Reply::Pending {
                token,
                wait_ticks: ticks,
            };
        }
        self.pending = None;
        self.finish(request)
    }
}

pub fn read(address: u32, width: Width, kind: crate::bus::AccessKind) -> Request {
    Request {
        address,
        width,
        kind,
        write: None,
    }
}

pub fn write(address: u32, value: u32, kind: crate::bus::AccessKind) -> Request {
    Request {
        address,
        width: Width::Long,
        kind,
        write: Some(value),
    }
}
