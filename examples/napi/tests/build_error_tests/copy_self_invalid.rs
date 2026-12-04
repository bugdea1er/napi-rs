use napi_derive::napi;

#[napi]
pub struct NonCopy {
  pub name: String,
}

#[napi]
impl NonCopy {
  #[napi]
  pub fn consume(self) -> String {
    self.name
  }
}

#[napi]
#[derive(Clone, Copy)]
pub struct CopyWithoutAttr {
  pub value: i32,
}

#[napi]
impl CopyWithoutAttr {
  #[napi]
  pub fn consume(self) -> i32 {
    self.value
  }
}

// Needed for the trybuild tests.
#[allow(unused)]
fn main() {}
