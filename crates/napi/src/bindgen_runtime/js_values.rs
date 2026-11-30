use std::{
  borrow::Borrow,
  marker::PhantomData,
  ptr,
  rc::Rc,
  sync::{Arc, Mutex},
};

use crate::{check_status, sys, Env, Error, JsValue, Result, Status, Value, ValueType};

mod array;
mod arraybuffer;
#[cfg(feature = "napi6")]
mod bigint;
mod boolean;
mod buffer;
mod class;
#[cfg(all(feature = "chrono_date", feature = "napi5"))]
mod date;
mod either;
mod external;
mod function;
mod map;
mod nil;
mod number;
mod object;
mod os_string;
mod promise;
mod promise_raw;
mod scope;
#[cfg(feature = "serde-json")]
mod serde;
mod set;
#[cfg(feature = "web_stream")]
mod stream;
mod string;
mod symbol;
mod task;
mod value_ref;

pub use crate::js_values::Unknown;
#[cfg(feature = "napi5")]
pub use crate::JsDate as Date;
pub use array::*;
pub use arraybuffer::*;
#[cfg(feature = "napi6")]
pub use bigint::*;
pub use buffer::*;
pub use class::*;
pub use either::*;
pub use external::*;
pub use function::*;
pub use nil::*;
pub use object::*;
pub use promise::*;
pub use promise_raw::*;
pub use scope::*;
#[cfg(feature = "web_stream")]
pub use stream::*;
pub use string::*;
pub use symbol::*;
pub use task::*;
pub use value_ref::*;

pub trait TypeName {
  fn type_name() -> &'static str;

  fn value_type() -> ValueType;
}

pub trait ToNapiValue: Sized {
  /// This function called to convert rust values to napi values
  ///
  /// # Safety
  /// The caller must guarantee that the `env` is a valid napi env pointer and the returned `napi_value` is a valid js value pointer.
  unsafe fn to_napi_value(env: sys::napi_env, val: Self) -> Result<sys::napi_value>;

  fn into_unknown(self, env: &Env) -> Result<Unknown<'_>> {
    let napi_val = unsafe { Self::to_napi_value(env.0, self)? };
    Ok(Unknown(
      Value {
        env: env.0,
        value: napi_val,
        value_type: ValueType::Unknown,
      },
      std::marker::PhantomData,
    ))
  }
}

impl ToNapiValue for sys::napi_value {
  unsafe fn to_napi_value(_env: sys::napi_env, val: Self) -> Result<sys::napi_value> {
    Ok(val)
  }
}

impl<'env, T: JsValue<'env>> ToNapiValue for T {
  unsafe fn to_napi_value(_env: sys::napi_env, val: Self) -> Result<sys::napi_value> {
    Ok(val.raw())
  }
}

pub trait FromNapiValue: Sized {
  /// This function called to convert napi values to native rust values
  ///
  /// # Safety
  ///
  /// The caller must ensure that:
  /// - The `env` is a valid napi env pointer
  /// - The `napi_val` is a valid js value pointer
  /// - The `napi_val` is a valid type that can be converted into `Self` using [ValidateNapiValue::validate]
  unsafe fn from_napi_value(env: sys::napi_env, napi_val: sys::napi_value) -> Result<Self>;

  fn from_unknown(value: Unknown) -> Result<Self> {
    unsafe { Self::from_napi_value(value.0.env, value.0.value) }
  }
}

pub trait FromNapiRef {
  /// This function called to convert napi values to native rust values
  ///
  /// # Safety
  ///
  /// The caller must ensure that:
  /// - The `env` is a valid napi env pointer
  /// - The `napi_val` is a valid js value pointer
  /// - The `napi_val` is a valid type that can be converted into `Self` using [ValidateNapiValue::validate]
  unsafe fn from_napi_ref(env: sys::napi_env, napi_val: sys::napi_value) -> Result<&'static Self>;
}

pub trait FromNapiMutRef {
  /// This function called to convert napi values to native rust values
  ///
  /// # Safety
  ///
  /// The caller must ensure that:
  /// - The `env` is a valid napi env pointer
  /// - The `napi_val` is a valid js value pointer
  /// - The `napi_val` is a valid type that can be converted into `Self` using [ValidateNapiValue::validate]
  unsafe fn from_napi_mut_ref(
    env: sys::napi_env,
    napi_val: sys::napi_value,
  ) -> Result<&'static mut Self>;
}

/// Dispatch marker used by generated callback glue for immutable reference arguments.
///
/// The extra reference on the preferred implementation gives `FromNapiRef` priority over the
/// `ToOwned` fallback without unstable specialization.
#[doc(hidden)]
pub struct NapiRefArg<T: ?Sized>(PhantomData<fn() -> T>);

impl<T: ?Sized> NapiRefArg<T> {
  #[doc(hidden)]
  pub const fn new() -> Self {
    Self(PhantomData)
  }
}

/// Selects immutable-reference conversion while preferring `FromNapiRef`.
#[doc(hidden)]
pub trait SelectNapiRefArg<T: ?Sized> {
  type Strategy: NapiRefArgStrategy<T>;

  #[doc(hidden)]
  fn select_napi_ref_arg(self) -> Self::Strategy;
}

#[doc(hidden)]
pub struct FromNapiRefStrategy<T: ?Sized>(PhantomData<fn() -> T>);

#[doc(hidden)]
pub struct ToOwnedStrategy<T: ?Sized>(PhantomData<fn() -> T>);

impl<T: FromNapiRef + ?Sized + 'static> SelectNapiRefArg<T> for &&NapiRefArg<T> {
  type Strategy = FromNapiRefStrategy<T>;

  fn select_napi_ref_arg(self) -> Self::Strategy {
    FromNapiRefStrategy(PhantomData)
  }
}

impl<T: ToOwned + ?Sized> SelectNapiRefArg<T> for &NapiRefArg<T>
where
  T::Owned: FromNapiValue,
{
  type Strategy = ToOwnedStrategy<T>;

  fn select_napi_ref_arg(self) -> Self::Strategy {
    ToOwnedStrategy(PhantomData)
  }
}

/// Converts an immutable reference argument while retaining the storage backing the reference.
#[doc(hidden)]
pub trait NapiRefArgStrategy<T: ?Sized> {
  type Storage;

  /// # Safety
  ///
  /// `env` and `napi_val` must be valid for the duration of the generated callback conversion.
  unsafe fn convert_napi_ref_arg(
    &self,
    env: sys::napi_env,
    napi_val: sys::napi_value,
  ) -> Result<Self::Storage>;

  #[doc(hidden)]
  fn borrow_napi_ref_arg<'a>(&self, storage: &'a Self::Storage) -> &'a T;
}

impl<T: FromNapiRef + ?Sized + 'static> NapiRefArgStrategy<T> for FromNapiRefStrategy<T> {
  type Storage = &'static T;

  unsafe fn convert_napi_ref_arg(
    &self,
    env: sys::napi_env,
    napi_val: sys::napi_value,
  ) -> Result<Self::Storage> {
    let value = unsafe { T::from_napi_ref(env, napi_val)? };
    // Third-party `FromNapiRef` implementations do not necessarily register their value with
    // the native borrow scope, so preserve the generated async root for this branch.
    unsafe { super::root_current_async_ref_arg(env, napi_val)? };
    Ok(value)
  }

  fn borrow_napi_ref_arg<'a>(&self, storage: &'a Self::Storage) -> &'a T {
    storage
  }
}

impl<T: ToOwned + ?Sized> NapiRefArgStrategy<T> for ToOwnedStrategy<T>
where
  T::Owned: FromNapiValue,
{
  type Storage = T::Owned;

  unsafe fn convert_napi_ref_arg(
    &self,
    env: sys::napi_env,
    napi_val: sys::napi_value,
  ) -> Result<Self::Storage> {
    unsafe { T::Owned::from_napi_value(env, napi_val) }
  }

  fn borrow_napi_ref_arg<'a>(&self, storage: &'a Self::Storage) -> &'a T {
    storage.borrow()
  }
}

/// Validates an immutable reference argument using the same dispatch branch as conversion.
#[doc(hidden)]
pub trait ValidateNapiRefArg<T: ?Sized> {
  /// # Safety
  ///
  /// `env` and `napi_val` must be valid Node-API values.
  unsafe fn validate_napi_ref_arg(
    &self,
    env: sys::napi_env,
    napi_val: sys::napi_value,
  ) -> Result<sys::napi_value>;
}

impl<T: FromNapiRef + ?Sized + 'static> ValidateNapiRefArg<T> for FromNapiRefStrategy<T>
where
  &'static T: ValidateNapiValue,
{
  unsafe fn validate_napi_ref_arg(
    &self,
    env: sys::napi_env,
    napi_val: sys::napi_value,
  ) -> Result<sys::napi_value> {
    unsafe { <&'static T as ValidateNapiValue>::validate(env, napi_val) }
  }
}

impl<T: ToOwned + ?Sized> ValidateNapiRefArg<T> for ToOwnedStrategy<T>
where
  T::Owned: FromNapiValue + ValidateNapiValue,
{
  unsafe fn validate_napi_ref_arg(
    &self,
    env: sys::napi_env,
    napi_val: sys::napi_value,
  ) -> Result<sys::napi_value> {
    unsafe { T::Owned::validate(env, napi_val) }
  }
}

#[cfg(test)]
mod ref_arg_tests {
  use super::*;

  #[derive(Clone, Debug, PartialEq)]
  struct Both(u8);

  static BORROWED_BOTH: Both = Both(1);

  impl FromNapiRef for Both {
    unsafe fn from_napi_ref(
      _env: sys::napi_env,
      _napi_val: sys::napi_value,
    ) -> Result<&'static Self> {
      Ok(&BORROWED_BOTH)
    }
  }

  impl FromNapiValue for Both {
    unsafe fn from_napi_value(_env: sys::napi_env, _napi_val: sys::napi_value) -> Result<Self> {
      Ok(Both(2))
    }
  }

  #[derive(Clone, Debug, PartialEq)]
  struct OwnedOnly(u8);

  impl FromNapiValue for OwnedOnly {
    unsafe fn from_napi_value(_env: sys::napi_env, _napi_val: sys::napi_value) -> Result<Self> {
      Ok(OwnedOnly(3))
    }
  }

  #[test]
  fn ref_arg_dispatch_prefers_from_napi_ref() {
    let marker = NapiRefArg::<Both>::new();
    let strategy = (&&marker).select_napi_ref_arg();
    let storage =
      unsafe { strategy.convert_napi_ref_arg(std::ptr::null_mut(), std::ptr::null_mut()) }.unwrap();
    assert!(std::ptr::eq(storage, &BORROWED_BOTH));
  }

  #[test]
  fn ref_arg_dispatch_falls_back_to_to_owned() {
    let marker = NapiRefArg::<OwnedOnly>::new();
    let strategy = (&&marker).select_napi_ref_arg();
    let storage =
      unsafe { strategy.convert_napi_ref_arg(std::ptr::null_mut(), std::ptr::null_mut()) }.unwrap();
    assert_eq!(storage, OwnedOnly(3));
    assert_eq!(strategy.borrow_napi_ref_arg(&storage), &OwnedOnly(3));
  }
}

impl<T: FromNapiRef + 'static> FromNapiValue for &T {
  unsafe fn from_napi_value(env: sys::napi_env, napi_val: sys::napi_value) -> Result<Self> {
    unsafe { T::from_napi_ref(env, napi_val) }
  }
}

impl<T: FromNapiMutRef + 'static> FromNapiValue for &mut T {
  unsafe fn from_napi_value(env: sys::napi_env, napi_val: sys::napi_value) -> Result<Self> {
    unsafe { T::from_napi_mut_ref(env, napi_val) }
  }
}

pub trait ValidateNapiValue: TypeName {
  /// This function called to validate whether napi value passed to rust is valid type.
  ///
  /// The reason why this function return `napi_value` is that if a `Promise<T>` passed in
  /// we need to return `Promise.reject(T)`, not the `T`.
  /// So we need to create `Promise.reject(T)` in this function.
  ///
  /// # Safety
  ///
  /// The caller must ensure that:
  /// - The `env` is a valid napi env pointer
  /// - The `napi_val` is a valid js value pointer
  unsafe fn validate(env: sys::napi_env, napi_val: sys::napi_value) -> Result<sys::napi_value> {
    let value_type = Self::value_type();

    let mut result = -1;
    check_status!(
      unsafe { sys::napi_typeof(env, napi_val, &mut result) },
      "Failed to detect napi value type",
    )?;

    let received_type = ValueType::from(result);
    if value_type == received_type {
      Ok(ptr::null_mut())
    } else {
      Err(Error::new(
        Status::InvalidArg,
        format!("Expect value to be {value_type}, but received {received_type}"),
      ))
    }
  }
}

impl<T: TypeName> TypeName for Option<T> {
  fn type_name() -> &'static str {
    T::type_name()
  }

  fn value_type() -> ValueType {
    T::value_type()
  }
}

impl<T: ValidateNapiValue> ValidateNapiValue for Option<T> {
  unsafe fn validate(env: sys::napi_env, napi_val: sys::napi_value) -> Result<sys::napi_value> {
    let mut result = -1;
    check_status!(
      unsafe { sys::napi_typeof(env, napi_val, &mut result) },
      "Failed to detect napi value type",
    )?;

    let received_type = ValueType::from(result);
    if received_type == ValueType::Null || received_type == ValueType::Undefined {
      Ok(ptr::null_mut())
    } else if let Ok(validate_ret) = unsafe { T::validate(env, napi_val) } {
      Ok(validate_ret)
    } else {
      Err(Error::new(
        Status::InvalidArg,
        format!(
          "Expect value to be Option<{}>, but received {}",
          T::value_type(),
          received_type
        ),
      ))
    }
  }
}

impl<T> FromNapiValue for Option<T>
where
  T: FromNapiValue,
{
  unsafe fn from_napi_value(env: sys::napi_env, napi_val: sys::napi_value) -> Result<Self> {
    let mut val_type = 0;

    check_status!(
      unsafe { sys::napi_typeof(env, napi_val, &mut val_type) },
      "Failed to convert napi value into rust type `Option<T>`",
    )?;

    match val_type {
      sys::ValueType::napi_undefined | sys::ValueType::napi_null => Ok(None),
      _ => Ok(Some(unsafe { T::from_napi_value(env, napi_val)? })),
    }
  }
}

impl<T> ToNapiValue for Option<T>
where
  T: ToNapiValue,
{
  unsafe fn to_napi_value(env: sys::napi_env, val: Self) -> Result<sys::napi_value> {
    match val {
      Some(val) => unsafe { T::to_napi_value(env, val) },
      None => {
        let mut ptr = ptr::null_mut();
        check_status!(
          unsafe { sys::napi_get_null(env, &mut ptr) },
          "Failed to convert rust type `Option<T>` into napi value",
        )?;
        Ok(ptr)
      }
    }
  }
}

impl<T> ToNapiValue for Result<T>
where
  T: ToNapiValue,
{
  unsafe fn to_napi_value(env: sys::napi_env, val: Self) -> Result<sys::napi_value> {
    match val {
      Ok(v) => unsafe { T::to_napi_value(env, v) },
      Err(e) => {
        let error_code = unsafe { String::to_napi_value(env, format!("{:?}", e.status))? };
        let reason = unsafe { String::to_napi_value(env, e.reason.clone())? };
        let mut error = ptr::null_mut();
        check_status!(
          unsafe { sys::napi_create_error(env, error_code, reason, &mut error) },
          "Failed to create napi error"
        )?;

        Ok(error)
      }
    }
  }
}

impl<T: TypeName> TypeName for Rc<T> {
  fn type_name() -> &'static str {
    T::type_name()
  }

  fn value_type() -> ValueType {
    T::value_type()
  }
}

impl<T: ValidateNapiValue> ValidateNapiValue for Rc<T> {
  unsafe fn validate(env: sys::napi_env, napi_val: sys::napi_value) -> Result<sys::napi_value> {
    let mut result = -1;
    check_status!(
      unsafe { sys::napi_typeof(env, napi_val, &mut result) },
      "Failed to detect napi value type",
    )?;

    let received_type = ValueType::from(result);
    if let Ok(validate_ret) = unsafe { T::validate(env, napi_val) } {
      Ok(validate_ret)
    } else {
      Err(Error::new(
        Status::InvalidArg,
        format!(
          "Expect value to be Rc<{}>, but received {}",
          T::value_type(),
          received_type
        ),
      ))
    }
  }
}

impl<T> FromNapiValue for Rc<T>
where
  T: FromNapiValue,
{
  unsafe fn from_napi_value(env: sys::napi_env, napi_val: sys::napi_value) -> Result<Self> {
    Ok(Rc::new(unsafe { T::from_napi_value(env, napi_val)? }))
  }
}

impl<T> ToNapiValue for Rc<T>
where
  T: ToNapiValue + Clone,
{
  unsafe fn to_napi_value(env: sys::napi_env, val: Self) -> Result<sys::napi_value> {
    unsafe { T::to_napi_value(env, (*val).clone()) }
  }
}

impl<T> ToNapiValue for &Rc<T>
where
  T: ToNapiValue + Clone,
{
  unsafe fn to_napi_value(env: sys::napi_env, val: Self) -> Result<sys::napi_value> {
    unsafe { T::to_napi_value(env, (**val).clone()) }
  }
}

impl<T> ToNapiValue for &mut Rc<T>
where
  T: ToNapiValue + Clone,
{
  unsafe fn to_napi_value(env: sys::napi_env, val: Self) -> Result<sys::napi_value> {
    unsafe { T::to_napi_value(env, (**val).clone()) }
  }
}

impl<T: TypeName> TypeName for Arc<T> {
  fn type_name() -> &'static str {
    T::type_name()
  }

  fn value_type() -> ValueType {
    T::value_type()
  }
}

impl<T: ValidateNapiValue> ValidateNapiValue for Arc<T> {
  unsafe fn validate(env: sys::napi_env, napi_val: sys::napi_value) -> Result<sys::napi_value> {
    let mut result = -1;
    check_status!(
      unsafe { sys::napi_typeof(env, napi_val, &mut result) },
      "Failed to detect napi value type",
    )?;

    let received_type = ValueType::from(result);
    if let Ok(validate_ret) = unsafe { T::validate(env, napi_val) } {
      Ok(validate_ret)
    } else {
      Err(Error::new(
        Status::InvalidArg,
        format!(
          "Expect value to be Arc<{}>, but received {}",
          T::value_type(),
          received_type
        ),
      ))
    }
  }
}

impl<T> FromNapiValue for Arc<T>
where
  T: FromNapiValue,
{
  unsafe fn from_napi_value(env: sys::napi_env, napi_val: sys::napi_value) -> Result<Self> {
    Ok(Arc::new(unsafe { T::from_napi_value(env, napi_val)? }))
  }
}

impl<T> ToNapiValue for Arc<T>
where
  T: ToNapiValue + Clone,
{
  unsafe fn to_napi_value(env: sys::napi_env, val: Self) -> Result<sys::napi_value> {
    unsafe { T::to_napi_value(env, (*val).clone()) }
  }
}

impl<T> ToNapiValue for &Arc<T>
where
  T: ToNapiValue + Clone,
{
  unsafe fn to_napi_value(env: sys::napi_env, val: Self) -> Result<sys::napi_value> {
    unsafe { T::to_napi_value(env, (**val).clone()) }
  }
}

impl<T> ToNapiValue for &mut Arc<T>
where
  T: ToNapiValue + Clone,
{
  unsafe fn to_napi_value(env: sys::napi_env, val: Self) -> Result<sys::napi_value> {
    unsafe { T::to_napi_value(env, (**val).clone()) }
  }
}

impl<T: TypeName> TypeName for Mutex<T> {
  fn type_name() -> &'static str {
    T::type_name()
  }

  fn value_type() -> ValueType {
    T::value_type()
  }
}

impl<T: ValidateNapiValue> ValidateNapiValue for Mutex<T> {
  unsafe fn validate(env: sys::napi_env, napi_val: sys::napi_value) -> Result<sys::napi_value> {
    let mut result = -1;
    check_status!(
      unsafe { sys::napi_typeof(env, napi_val, &mut result) },
      "Failed to detect napi value type",
    )?;

    let received_type = ValueType::from(result);
    if let Ok(validate_ret) = unsafe { T::validate(env, napi_val) } {
      Ok(validate_ret)
    } else {
      Err(Error::new(
        Status::InvalidArg,
        format!(
          "Expect value to be Mutex<{}>, but received {}",
          T::value_type(),
          received_type
        ),
      ))
    }
  }
}

impl<T> FromNapiValue for Mutex<T>
where
  T: FromNapiValue,
{
  unsafe fn from_napi_value(env: sys::napi_env, napi_val: sys::napi_value) -> Result<Self> {
    Ok(Mutex::new(unsafe { T::from_napi_value(env, napi_val)? }))
  }
}

impl<T> ToNapiValue for Mutex<T>
where
  T: ToNapiValue + Clone,
{
  unsafe fn to_napi_value(env: sys::napi_env, val: Self) -> Result<sys::napi_value> {
    unsafe {
      match val.lock() {
        Ok(inner) => T::to_napi_value(env, inner.clone()),
        Err(_) => Err(Error::new(
          Status::GenericFailure,
          "Failed to acquire a lock",
        )),
      }
    }
  }
}

impl<T> ToNapiValue for &Mutex<T>
where
  T: ToNapiValue + Clone,
{
  unsafe fn to_napi_value(env: sys::napi_env, val: Self) -> Result<sys::napi_value> {
    unsafe {
      match val.lock() {
        Ok(inner) => T::to_napi_value(env, inner.clone()),
        Err(_) => Err(Error::new(
          Status::GenericFailure,
          "Failed to acquire a lock",
        )),
      }
    }
  }
}

impl<T> ToNapiValue for &mut Mutex<T>
where
  T: ToNapiValue + Clone,
{
  unsafe fn to_napi_value(env: sys::napi_env, val: Self) -> Result<sys::napi_value> {
    ToNapiValue::to_napi_value(env, &*val)
  }
}
