//! Providers own lifecycles; factories only create.

mod assisted;
mod instance;
mod lazy;
mod provide;
mod singleton;
mod transient;

pub use assisted::{AssistedFactory, AssistedProvider};
pub use lazy::LazySingletonProvider;
pub use provide::{Provide, ProviderRef};
pub use singleton::SingletonProvider;
pub use transient::TransientProvider;

#[cfg(test)]
mod tests;
