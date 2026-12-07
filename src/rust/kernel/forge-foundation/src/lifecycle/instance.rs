macro_rules! instance_provider {
    ($name:ident < $($generic:ident),* >) => {
        impl<T: ?Sized, $($generic),*> InstanceProvider<T> for $name<T, $($generic),*>
        where
            Self: Provide<T>,
        {
            type Error = FoundationError;
            type Lease<'a>
                = Arc<T>
            where
                Self: 'a,
                T: 'a;
            fn acquire<'a>(&'a self) -> Result<Arc<T>, FoundationError>
            where
                T: 'a,
            {
                self.provide()
            }
        }
    };
}

pub(super) use instance_provider;
