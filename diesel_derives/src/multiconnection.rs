use proc_macro2::TokenStream;
use syn::DeriveInput;

struct ConnectionVariant<'a> {
    ty: &'a syn::Type,
    name: &'a syn::Ident,
}

pub fn derive(item: DeriveInput) -> syn::Result<TokenStream> {
    let helper = MultiHelper::from_derive_input(&item);
    let syn::Data::Enum(e) = &item.data else {
        return Err(syn::Error::new_spanned(
            &item.ident,
            "Only enums are supported as multiconnection type",
        ));
    };
    let connection_types = e
        .variants
        .iter()
        .map(|v| match &v.fields {
            syn::Fields::Unnamed(f) if f.unnamed.len() == 1 => Ok(ConnectionVariant {
                ty: &f.unnamed.first().unwrap().ty,
                name: &v.ident,
            }),
            _ => Err(syn::Error::new_spanned(
                v,
                "Only enums with one field per variant are supported",
            )),
        })
        .collect::<syn::Result<Vec<_>>>()?;
    let backend = generate_backend(&connection_types, &helper);
    let query_builder = generate_querybuilder(&connection_types, &helper.conn_backend);
    let bind_collector = generate_bind_collector(&connection_types, &helper);
    let row = generate_row(&connection_types, &helper);
    let connection = generate_connection_impl(&connection_types, &item.ident, &helper);

    Ok(quote::quote! {
        mod multi_connection_impl {
            use super::*;

            mod backend {
                use super::*;
                #backend
            }

            mod query_builder {
                use super::*;
                #query_builder
            }

            mod bind_collector {
                use super::*;
                #bind_collector
            }

            mod row {
                use super::*;
                #row
            }

            mod connection {
                use super::*;
                #connection
            }

            pub use self::backend::{MultiBackend, MultiRawValue};
            pub use self::row::{MultiRow, MultiField};
        }

        pub use self::multi_connection_impl::{MultiBackend, MultiRow, MultiRawValue, MultiField};
    })
}

/// A helper struct containing common tokens used in the sync and async in similar.
struct MultiHelper {
    is_async: bool,
    /// Type of Connection trait.
    conn: TokenStream,
    /// Trait with the Backend Type.
    conn_backend: TokenStream,
    /// Trait implementing the load function.
    conn_load: TokenStream,
    /// The multi connection helper trait, used to cast to Any.
    multi_conn_helper: TokenStream,
    /// Type of the SimpleConnection trait.
    simple_connection: TokenStream,
    /// Type of the TransactionManager trait.
    transaction_manager: TokenStream,
    /// `.await` or empty
    await_token: Option<TokenStream>,
    /// `async` or empty
    async_token: Option<TokenStream>,
}

impl MultiHelper {
    fn new(is_async: bool) -> Self {
        let conn = if is_async {
            quote::quote! { diesel_async::AsyncConnection }
        } else {
            quote::quote! { diesel::connection::Connection }
        };

        let conn_backend = if is_async {
            quote::quote! { diesel_async::AsyncConnectionCore }
        } else {
            quote::quote! { diesel::connection::Connection }
        };

        let conn_load = if is_async {
            quote::quote! { diesel_async::AsyncConnectionCore }
        } else {
            quote::quote! { diesel::connection::LoadConnection }
        };

        let multi_conn_helper = if is_async {
            quote::quote! { diesel_async::AsyncMultiConnectionHelper }
        } else {
            quote::quote! { diesel::internal::derives::multiconnection::MultiConnectionHelper }
        };

        let await_token = if is_async {
            Some(quote::quote! { .await })
        } else {
            None
        };

        let async_token = if is_async {
            Some(quote::quote! { async })
        } else {
            None
        };

        let simple_connection = if is_async {
            quote::quote! { diesel_async::SimpleAsyncConnection }
        } else {
            quote::quote! { diesel::connection::SimpleConnection }
        };

        let transaction_manager = if is_async {
            quote::quote! { diesel_async::TransactionManager }
        } else {
            quote::quote! { diesel::connection::TransactionManager }
        };

        Self {
            is_async,
            conn,
            conn_load,
            conn_backend,
            multi_conn_helper,
            await_token,
            async_token,
            simple_connection,
            transaction_manager,
        }
    }

    fn from_derive_input(item: &DeriveInput) -> MultiHelper {
        let is_async = item
            .attrs
            .iter()
            .any(|a| matches!(&a.meta, syn::Meta::Path(ident) if ident.is_ident("diesel_async")));
        Self::new(is_async)
    }
}

fn generate_connection_impl(
    connection_types: &[ConnectionVariant],
    ident: &syn::Ident,
    helper: &MultiHelper,
) -> TokenStream {
    let MultiHelper {
        is_async,
        conn,
        conn_backend,
        multi_conn_helper,
        await_token,
        async_token,
        conn_load,
        simple_connection,
        transaction_manager,
        ..
    } = helper;
    let is_async = *is_async;

    let batch_execute_impl = connection_types.iter().map(|c| {
        let ident = c.name;
        quote::quote! {
            Self::#ident(conn) => conn.batch_execute(query)#await_token
        }
    });

    let conn_backend_impl = if is_async {
        None
    } else {
        Some(quote::quote! { type Backend = super::MultiBackend; })
    };

    let execute_returning_count_var = connection_types.iter().map(|c| {
        let ident = c.name;
        let ty = c.ty;
        let ref_token = (!is_async).then_some(quote::quote! { & });
        quote::quote! {
            Self::#ident(conn) => {
                let query = SerializedQuery {
                    inner: source,
                    backend: MultiBackend::#ident(::core::default::Default::default()),
                    query_builder: super::query_builder::MultiQueryBuilder::#ident(::core::default::Default::default()),
                    p: std::marker::PhantomData::<#ty>,
                };
                <#ty as #conn_backend>::execute_returning_count(conn, #ref_token query)
            }
        }
    }).collect::<Vec<_>>();

    let impl_execute_returning_count_async = if is_async {
        Some(quote::quote! {
            fn execute_returning_count<'conn, 'query, T>(
                &'conn mut self,
                source: T,
            ) -> Self::ExecuteFuture<'conn, 'query>
            where
                T: diesel::query_builder::QueryFragment<Self::Backend> + diesel::query_builder::QueryId + 'query,
            {
                match self {
                    #(#execute_returning_count_var,)*
                }
            }
        })
    } else {
        None
    };
    let inner_query = if is_async {
        quote::quote!(source.as_query())
    } else {
        quote::quote!(source)
    };

    let load_query = |ty, variant_ident| {
        quote::quote! {
            let query = SerializedQuery {
                inner: #inner_query,
                backend: MultiBackend::#variant_ident(::core::default::Default::default()),
                query_builder: super::query_builder::MultiQueryBuilder::#variant_ident(::core::default::Default::default()),
                p: std::marker::PhantomData::<#ty>,
            };
            let r = <#ty as #conn_load>::load(conn, query);
        }
    };

    let impl_execute_returning_count = if is_async {
        None
    } else {
        Some(quote::quote! {
            fn execute_returning_count<T>(&mut self, source: &T) -> diesel::result::QueryResult<usize>
            where
                T: diesel::query_builder::QueryFragment<Self::Backend> + diesel::query_builder::QueryId,
            {
                self.__diesel_execute_returning_count_erased(erase_query(source))
            }
        })
    };

    let load_impl = if is_async {
        let load_var_impl = connection_types.iter().map(|c| {
            let variant_ident = c.name;
            let ty = &c.ty;
            let load_query = load_query(ty, variant_ident);
            quote::quote! {
                Self::#variant_ident(conn) => {
                    #load_query
                    ::std::boxed::Box::pin(async move {
                        ::core::result::Result::Ok(::std::boxed::Box::pin(
                            diesel_async::futures_util::StreamExt::map(r.await?, |result| result.map(super::row::MultiRow::#variant_ident))
                        ) as Self::Stream<'conn, 'query>)
                    })
                }
            }
        });
        quote::quote! {
            impl #conn_load for MultiConnection {
                type LoadFuture<'conn, 'query> = diesel_async::futures_util::future::BoxFuture<'conn, diesel::QueryResult<Self::Stream<'conn, 'query>>>;
                type ExecuteFuture<'conn, 'query> = diesel_async::futures_util::future::BoxFuture<'conn, diesel::QueryResult<usize>>;
                type Stream<'conn, 'query> = diesel_async::futures_util::stream::BoxStream<'conn, diesel::QueryResult<Self::Row<'conn, 'query>>>;
                type Row<'conn, 'query> = super::MultiRow<'conn, 'query>;

                type Backend = super::MultiBackend;

                fn load<'conn, 'query, T>(
                    &'conn mut self,
                    source: T,
                ) -> Self::LoadFuture<'conn, 'query>
                where
                    T: diesel::query_builder::AsQuery + 'query,
                    T::Query: diesel::query_builder::QueryFragment<Self::Backend> + diesel::query_builder::QueryId + 'query,
                {
                    match self {
                        #(#load_var_impl,)*
                    }
                }

                #impl_execute_returning_count_async
            }
        }
    } else {
        let load_var_impl = connection_types.iter().map(|c| {
            let variant_ident = c.name;
            let ty = &c.ty;
            let load_query = load_query(ty, variant_ident);
            quote::quote! {
                Self::#variant_ident(conn) => {
                    #load_query
                    ::core::result::Result::Ok(super::row::MultiCursor::#variant_ident(r?))
                }
            }
        });
        quote::quote! {
            impl #conn_load for MultiConnection
            {
                type Cursor<'conn, 'query> = super::row::MultiCursor<'conn, 'query>;
                type Row<'conn, 'query> = super::MultiRow<'conn, 'query>;

                fn load<'conn, 'query, T>(
                    &'conn mut self,
                    source: T,
                ) -> diesel::result::QueryResult<Self::Cursor<'conn, 'query>>
                where
                    T: diesel::query_builder::Query + diesel::query_builder::QueryFragment<Self::Backend> + diesel::query_builder::QueryId + 'query,
                    Self::Backend: diesel::expression::QueryMetadata<T::SqlType>,
                {
                    self.__diesel_load_erased(erase_query(source))
                }

            }

            // Not generic over the query: compiled once instead of once per query type
            impl MultiConnection {
                fn __diesel_load_erased<'conn, 'query>(
                    &'conn mut self,
                    source: ::std::boxed::Box<dyn diesel::query_builder::QueryFragment<MultiBackend> + 'query>,
                ) -> diesel::result::QueryResult<super::row::MultiCursor<'conn, 'query>> {
                     match self {
                         #(#load_var_impl,)*
                     }
                 }

                fn __diesel_execute_returning_count_erased(
                    &mut self,
                    source: ::std::boxed::Box<dyn diesel::query_builder::QueryFragment<MultiBackend> + '_>,
                ) -> diesel::result::QueryResult<usize> {
                    match self {
                        #(#execute_returning_count_var,)*
                    }
                }
            }
        }
    };

    let instrumentation_impl = connection_types.iter().map(|c| {
        let variant_ident = c.name;
        quote::quote! {
            Self::#variant_ident(conn) => {
                #conn::set_instrumentation(conn, instrumentation);
            }
        }
    });

    let set_cache_impl = connection_types.iter().map(|c| {
        let variant_ident = c.name;
        quote::quote! {
            Self::#variant_ident(conn) => {
                #conn::set_prepared_statement_cache_size(conn, size);
            }
        }
    });

    let get_instrumentation_impl = connection_types.iter().map(|c| {
        let variant_ident = c.name;
        quote::quote! {
            Self::#variant_ident(conn) => {
                #conn::instrumentation(conn)
            }
        }
    });

    let establish_impls = connection_types.iter().map(|c| {
        let ident = c.name;
        let ty = c.ty;
        quote::quote! {
            if let ::core::result::Result::Ok(conn) = #ty::establish(database_url)#await_token {
                return ::core::result::Result::Ok(Self::#ident(conn));
            }
        }
    });

    let begin_transaction_impl = connection_types.iter().map(|c| {
        let ident = c.name;
        let ty = c.ty;
        quote::quote! {
            Self::#ident(conn) => <#ty as #conn>::TransactionManager::begin_transaction(conn)#await_token
        }
    });

    let commit_transaction_impl = connection_types.iter().map(|c| {
        let ident = c.name;
        let ty = c.ty;
        quote::quote! {
            Self::#ident(conn) => <#ty as #conn>::TransactionManager::commit_transaction(conn)#await_token
        }
    });

    let rollback_transaction_impl = connection_types.iter().map(|c| {
        let ident = c.name;
        let ty = c.ty;
        quote::quote! {
            Self::#ident(conn) => <#ty as #conn>::TransactionManager::rollback_transaction(conn)#await_token
        }
    });

    let is_broken_transaction_manager_impl = connection_types.iter().map(|c| {
        let ident = c.name;
        let ty = c.ty;
        quote::quote! {
            Self::#ident(conn) => <#ty as #conn>::TransactionManager::is_broken_transaction_manager(conn)
        }
    });

    let transaction_manager_status_mut_impl = connection_types.iter().map(|c| {
        let ident = c.name;
        let ty = c.ty;
        quote::quote! {
            Self::#ident(conn) => <#ty as #conn>::TransactionManager::transaction_manager_status_mut(conn)
        }
    });

    let bind_param_helper_impl = connection_types.iter().map(|c| {
        let ident = c.name;
        let ty = c.ty;
        quote::quote! {
            impl BindParamHelper for #ty {
                fn handle_inner_pass<'a, 'b: 'a>(
                    outer_collector: &mut <Self::Backend as diesel::backend::Backend>::BindCollector<'a>,
                    lookup: &mut <Self::Backend as diesel::sql_types::TypeMetadata>::MetadataLookup,
                    backend: &'b MultiBackend,
                    q: &'b impl diesel::query_builder::QueryFragment<MultiBackend>,
                ) -> diesel::QueryResult<()> {
                    use #multi_conn_helper;

                    let mut collector = super::bind_collector::MultiBindCollector::#ident(::core::default::Default::default());
                    let lookup = Self::to_any(lookup);
                    q.collect_binds(&mut collector, lookup, backend)?;
                    if let super::bind_collector::MultiBindCollector::#ident(collector) = collector {
                        *outer_collector = collector;
                    }
                    ::core::result::Result::Ok(())
                }
            }
        }
    });

    let migration_connection_impl = if is_async {
        None
    } else {
        let impl_migration_connection_setup = connection_types.iter().map(|c| {
            let ident = c.name;
            quote::quote! {
                Self::#ident(conn) => {
                    use diesel::migration::MigrationConnection;
                    conn.setup()
                }
            }
        });
        let impl_migration_connection_read = connection_types.iter().map(|c| {
            let ident = c.name;
            quote::quote! {
                Self::#ident(conn) => {
                    use diesel::migration::MigrationConnection;
                    conn.read_search_path()
                }
            }
        });

        let impl_migration_connection_set = connection_types.iter().map(|c| {
            let ident = c.name;
            quote::quote! {
                Self::#ident(conn) => {
                    use diesel::migration::MigrationConnection;
                    conn.set_search_path(search_path)
                }
            }
        });
        Some(quote::quote! {
            impl diesel::migration::MigrationConnection for MultiConnection {
                fn setup(&mut self) -> diesel::QueryResult<usize> {
                    match self {
                        #(#impl_migration_connection_setup,)*
                    }
                }
                fn read_search_path(&mut self) -> diesel::QueryResult<::core::option::Option<::std::string::String>> {
                    match self {
                        #(#impl_migration_connection_read,)*
                    }
                }

                fn set_search_path(&mut self, search_path: &str) -> diesel::QueryResult<()> {
                    match self {
                        #(#impl_migration_connection_set,)*
                    }
                }
            }
        })
    };

    let impl_begin_test_transaction = connection_types.iter().map(|c| {
        let ident = c.name;
        quote::quote! {
            Self::#ident(conn) => conn.begin_test_transaction()#await_token
        }
    });

    let r2d2_impl = if is_async {
        None
    } else {
        let impl_ping_r2d2 = connection_types.iter().map(|c| {
            let ident = c.name;
            quote::quote! {
                Self::#ident(conn) => conn.ping()
            }
        });

        let impl_is_broken_r2d2 = connection_types.iter().map(|c| {
            let ident = c.name;
            quote::quote! {
                Self::#ident(conn) => conn.is_broken()
            }
        });
        Some(quote::quote! {
            diesel::internal::derives::multiconnection::expand_r2d2! {
                impl diesel::r2d2::R2D2Connection for MultiConnection {
                    fn ping(&mut self) -> diesel::QueryResult<()> {
                        use diesel::r2d2::R2D2Connection;
                        match self {
                            #(#impl_ping_r2d2,)*
                        }
                    }

                    fn is_broken(&mut self) -> bool {
                        use diesel::r2d2::R2D2Connection;
                        match self {
                            #(#impl_is_broken_r2d2,)*
                        }
                    }
                }
            }
        })
    };

    let simple_impls = if is_async {
        quote::quote! { diesel_async::expand_pool! { impl diesel_async::pooled_connection::PoolableConnection for MultiConnection {} } }
    } else {
        quote::quote! { impl diesel::internal::derives::multiconnection::ConnectionSealed for MultiConnection {} }
    };

    quote::quote! {
        pub(super) use super::#ident as MultiConnection;

        impl #simple_connection for MultiConnection {
            #async_token fn batch_execute(&mut self, query: &str) -> diesel::result::QueryResult<()> {
                match self {
                    #(#batch_execute_impl,)*
                }
            }
        }

        #simple_impls

        struct SerializedQuery<T, C> {
            inner: T,
            backend: MultiBackend,
            query_builder: super::query_builder::MultiQueryBuilder,
            p: std::marker::PhantomData<C>,
        }

        trait BindParamHelper: #conn {
            fn handle_inner_pass<'a, 'b: 'a>(
                collector: &mut <Self::Backend as diesel::backend::Backend>::BindCollector<'a>,
                lookup: &mut <Self::Backend as diesel::sql_types::TypeMetadata>::MetadataLookup,
                backend: &'b MultiBackend,
                q: &'b impl diesel::query_builder::QueryFragment<MultiBackend>,
            ) -> diesel::QueryResult<()>;
        }

        #(#bind_param_helper_impl)*

        impl<T, DB, C> diesel::query_builder::QueryFragment<DB> for SerializedQuery<T, C>
        where
            DB: diesel::backend::Backend + 'static,
            T: diesel::query_builder::QueryFragment<MultiBackend>,
            C: #conn_backend<Backend = DB> + BindParamHelper + #multi_conn_helper,
        {
            fn walk_ast<'b>(
                &'b self,
                mut pass: diesel::query_builder::AstPass<'_, 'b, DB>,
            ) -> diesel::QueryResult<()> {
                use diesel::query_builder::QueryBuilder;
                use diesel::internal::derives::multiconnection::AstPassHelper;

                let mut query_builder = self.query_builder.duplicate();
                self.inner.to_sql(&mut query_builder, &self.backend)?;
                pass.push_sql(&query_builder.finish());
                if !self.inner.is_safe_to_cache_prepared(&self.backend)? {
                    pass.unsafe_to_cache_prepared();
                }
                if let ::core::option::Option::Some((outer_collector, lookup)) = pass.bind_collector() {
                    C::handle_inner_pass(outer_collector, lookup, &self.backend, &self.inner)?;
                }
                if let ::core::option::Option::Some((formatter, _backend)) = pass.debug_binds() {
                    let pass = diesel::query_builder::AstPass::<MultiBackend>::collect_debug_binds_pass(formatter, &self.backend);
                    self.inner.walk_ast(pass)?;
                }
                if let ::core::option::Option::Some((count, _backend)) = pass.count_binds() {
                    *count = self.inner.count_binds(&self.backend)?;
                }
                ::core::result::Result::Ok(())
            }
        }

        // `SerializedQuery` renders its SQL at runtime anyway, so the backend connections
        // gain nothing from the concrete query type. Boxing it means `load`,
        // `execute_returning_count`, the statement cache and the bind handling of every
        // backend are instantiated once per backend, not once per query and backend.
        #[allow(dead_code)] // unused for async connections
        fn erase_query<'q, T>(t: T) -> ::std::boxed::Box<dyn diesel::query_builder::QueryFragment<MultiBackend> + 'q>
        where
            T: diesel::query_builder::QueryFragment<MultiBackend> + 'q,
         {
            ::std::boxed::Box::new(t)
        }

        // The query type is not known after `erase_query`, so there is no static query id:
        // the statement cache keys prepared statements by their SQL instead.
        impl<T, C> diesel::query_builder::QueryId for SerializedQuery<T, C> {
            type QueryId = ();

            const HAS_STATIC_QUERY_ID: bool = false;
         }

        impl<T, C> diesel::query_builder::Query for SerializedQuery<T, C> {
            // we use untyped here as this does not really matter
            // + that type is supported for all backends
            type SqlType = diesel::sql_types::Untyped;
        }

        impl #conn for MultiConnection {
            #conn_backend_impl

            type TransactionManager = Self;

            #async_token fn establish(database_url: &str) -> diesel::ConnectionResult<Self> {
                #(#establish_impls)*
                ::core::result::Result::Err(diesel::ConnectionError::BadConnection("Invalid connection url for multiconnection".into()))
            }
            #impl_execute_returning_count

            fn transaction_state(
                &mut self,
            ) -> &mut <Self::TransactionManager as #transaction_manager<Self>>::TransactionStateData {
                self
            }

            fn instrumentation(&mut self) -> &mut dyn diesel::connection::Instrumentation {
                match self {
                    #(#get_instrumentation_impl,)*
                }
            }

            fn set_instrumentation(&mut self, instrumentation: impl diesel::connection::Instrumentation) {
                match self {
                    #(#instrumentation_impl,)*
                }
            }

            fn set_prepared_statement_cache_size(&mut self, size: diesel::connection::CacheSize) {
                match self {
                    #(#set_cache_impl,)*
                }
            }

            #async_token fn begin_test_transaction(&mut self) -> diesel::QueryResult<()> {
                match self {
                    #(#impl_begin_test_transaction,)*
                }
            }
        }

        #load_impl

        impl #transaction_manager<MultiConnection> for MultiConnection {
            type TransactionStateData = Self;

            #async_token fn begin_transaction(conn: &mut MultiConnection) -> diesel::QueryResult<()> {
                match conn {
                    #(#begin_transaction_impl,)*
                }
            }

            #async_token fn rollback_transaction(conn: &mut MultiConnection) -> diesel::QueryResult<()> {
                match conn {
                    #(#rollback_transaction_impl,)*
                }
            }

            #async_token fn commit_transaction(conn: &mut MultiConnection) -> diesel::QueryResult<()> {
                match conn {
                    #(#commit_transaction_impl,)*
                }
            }

            fn transaction_manager_status_mut(conn: &mut MultiConnection) -> &mut diesel::connection::TransactionManagerStatus {
                match conn {
                    #(#transaction_manager_status_mut_impl,)*
                }
            }

            fn is_broken_transaction_manager(conn: &mut MultiConnection) -> bool {
                match conn {
                    #(#is_broken_transaction_manager_impl,)*
                }
            }
        }

        #migration_connection_impl

        #r2d2_impl
    }
}

fn generate_row(connection_types: &[ConnectionVariant], helper: &MultiHelper) -> TokenStream {
    let MultiHelper {
        is_async,
        conn_load,
        conn_backend,
        ..
    } = helper;
    let is_async = *is_async;
    let row_variants = connection_types.iter().map(|c| {
        let ident = c.name;
        let ty = c.ty;
        quote::quote! {
            #ident(<#ty as #conn_load>::Row<'conn, 'query>)
        }
    });

    let field_variants = connection_types.iter().map(|c| {
        let ident = c.name;
        let ty = c.ty;
        quote::quote! {
            #ident(<<#ty as #conn_load>::Row<'conn, 'query> as diesel::row::Row<'conn, <#ty as #conn_backend>::Backend>>::Field<'query>)
        }
    });

    let field_name_impl = connection_types.iter().map(|c| {
        let ident = c.name;
        quote::quote! {
            Self::#ident(f) => f.field_name()
        }
    });

    let field_value_impl = connection_types.iter().map(|c| {
        let ident = c.name;
        quote::quote! {
            Self::#ident(f) => f.value().map(super::MultiRawValue::#ident)
        }
    });

    let row_index_impl = connection_types
        .iter()
        .map(|c| {
            let ident = c.name;
            quote::quote! {
                Self::#ident(r) => r.idx(idx)
            }
        })
        .collect::<Vec<_>>();
    let row_index_impl = &row_index_impl;

    let cursor_impl = if is_async {
        None
    } else {
        let cursor_variants = connection_types.iter().map(|c| {
            let ident = c.name;
            let ty = c.ty;
            quote::quote! {
                #ident(<#ty as #conn_load>::Cursor<'conn, 'query>)
            }
        });
        let iterator_impl = connection_types.iter().map(|c| {
            let ident = c.name;
            quote::quote! {
                Self::#ident(r) => ::core::option::Option::Some(r.next()?.map(MultiRow::#ident))
            }
        });

        Some(quote::quote! {
            pub enum MultiCursor<'conn, 'query> {
                #(#cursor_variants,)*
            }

            impl<'conn, 'query> ::core::iter::Iterator for MultiCursor<'conn, 'query> {
                type Item = diesel::QueryResult<MultiRow<'conn, 'query>>;

                fn next(&mut self) -> ::core::option::Option<Self::Item> {
                    match self {
                        #(#iterator_impl,)*
                    }
                }
            }
        })
    };

    let field_count_impl = connection_types.iter().map(|c| {
        let ident = c.name;
        quote::quote! {
            Self::#ident(r) => r.field_count()
        }
    });

    let get_field_impl = connection_types.iter().map(|c| {
        let ident = c.name;
        quote::quote! {
            Self::#ident(r) => r.get(idx).map(MultiField::#ident)
        }
    });

    quote::quote! {

        pub enum MultiRow<'conn, 'query> {
            #(#row_variants,)*

        }

        impl<'conn, 'query> diesel::internal::derives::multiconnection::RowSealed for MultiRow<'conn, 'query> {}

        pub enum MultiField<'conn: 'query, 'query> {
            #(#field_variants,)*
        }

        impl<'conn, 'query> diesel::row::Field<'conn, super::MultiBackend> for MultiField<'conn, 'query> {
            fn field_name(&self) -> ::core::option::Option<&str> {
                use diesel::row::Field;

                match self {
                    #(#field_name_impl,)*
                }
            }

            fn value(&self) -> ::core::option::Option<<super::MultiBackend as diesel::backend::Backend>::RawValue<'_>> {
                use diesel::row::Field;

                match self {
                    #(#field_value_impl,)*
                }
            }
        }

        impl<'conn, 'query, 'c> diesel::row::RowIndex<&'c str> for MultiRow<'conn, 'query> {
            fn idx(&self, idx: &'c str) -> ::core::option::Option<usize> {
                use diesel::row::RowIndex;

                match self {
                    #(#row_index_impl,)*
                }
            }
        }

        impl<'conn, 'query> diesel::row::RowIndex<usize> for MultiRow<'conn, 'query> {
            fn idx(&self, idx: usize) -> ::core::option::Option<usize> {
                use diesel::row::RowIndex;

                match self {
                    #(#row_index_impl,)*
                }
            }
        }

        impl<'conn, 'query> diesel::row::Row<'conn, super::MultiBackend> for MultiRow<'conn, 'query> {
            type Field<'a> = MultiField<'a, 'a> where 'conn: 'a, Self: 'a;
            type InnerPartialRow = Self;

            fn field_count(&self) -> usize {
                use diesel::row::Row;
                match self {
                    #(#field_count_impl,)*
                }
            }

            fn get<'b, I>(&'b self, idx: I) -> ::core::option::Option<Self::Field<'b>>
            where
                'conn: 'b,
                Self: diesel::row::RowIndex<I>,
            {
                use diesel::row::{RowIndex, Row};
                let idx = self.idx(idx)?;

                match self {
                    #(#get_field_impl,)*
                }
            }

            fn partial_row(
                &self,
                range: std::ops::Range<usize>,
            ) -> diesel::internal::derives::multiconnection::PartialRow<'_, Self::InnerPartialRow> {
                diesel::internal::derives::multiconnection::PartialRow::new(self, range)
            }
        }
        #cursor_impl

    }
}

fn generate_bind_collector(
    connection_types: &[ConnectionVariant],
    helper: &MultiHelper,
) -> TokenStream {
    let MultiHelper {
        multi_conn_helper,
        conn_backend,
        ..
    } = helper;

    let mut to_sql_impls = [
        (
            quote::quote!(diesel::sql_types::SmallInt),
            quote::quote!(i16),
        ),
        (
            quote::quote!(diesel::sql_types::Integer),
            quote::quote!(i32),
        ),
        (quote::quote!(diesel::sql_types::BigInt), quote::quote!(i64)),
        (quote::quote!(diesel::sql_types::Double), quote::quote!(f64)),
        (quote::quote!(diesel::sql_types::Float), quote::quote!(f32)),
        (quote::quote!(diesel::sql_types::Text), quote::quote!(str)),
        (
            quote::quote!(diesel::sql_types::Binary),
            quote::quote!([u8]),
        ),
        (quote::quote!(diesel::sql_types::Bool), quote::quote!(bool)),
    ]
    .into_iter()
    .map(|t| generate_to_sql_impls(t, connection_types))
    .collect::<Vec<_>>();
    let numeric_impl = generate_to_sql_impls(
        (
            quote::quote!(diesel::sql_types::Numeric),
            quote::quote!(diesel::internal::derives::multiconnection::bigdecimal::BigDecimal),
        ),
        connection_types,
    );
    to_sql_impls.push(quote::quote! {
        diesel::internal::derives::multiconnection::expand_numeric! {#numeric_impl}
    });
    let chrono_impls = [
        (
            quote::quote!(diesel::sql_types::Timestamp),
            quote::quote!(diesel::internal::derives::multiconnection::chrono::NaiveDateTime),
        ),
        (
            quote::quote!(diesel::sql_types::Date),
            quote::quote!(diesel::internal::derives::multiconnection::chrono::NaiveDate),
        ),
        (
            quote::quote!(diesel::sql_types::Time),
            quote::quote!(diesel::internal::derives::multiconnection::chrono::NaiveTime),
        ),
    ]
    .into_iter()
    .map(|t| generate_to_sql_impls(t, connection_types))
    .map(|p| {
        quote::quote! {
            diesel::internal::derives::multiconnection::expand_chrono! {#p}
        }
    });
    to_sql_impls.extend(chrono_impls);

    let time_impls = [
        (
            quote::quote!(diesel::sql_types::Timestamp),
            quote::quote!(diesel::internal::derives::multiconnection::time::PrimitiveDateTime),
        ),
        (
            quote::quote!(diesel::sql_types::Time),
            quote::quote!(diesel::internal::derives::multiconnection::time::Time),
        ),
        (
            quote::quote!(diesel::sql_types::Date),
            quote::quote!(diesel::internal::derives::multiconnection::time::Date),
        ),
    ]
    .into_iter()
    .map(|t| generate_to_sql_impls(t, connection_types))
    .map(|p| quote::quote! {diesel::internal::derives::multiconnection::expand_time!{#p}});
    to_sql_impls.extend(time_impls);

    let jiff_impls = [
        (
            quote::quote!(diesel::sql_types::Timestamp),
            quote::quote!(diesel::internal::derives::multiconnection::jiff::civil::DateTime),
        ),
        (
            quote::quote!(diesel::sql_types::Time),
            quote::quote!(diesel::internal::derives::multiconnection::jiff::civil::Time),
        ),
        (
            quote::quote!(diesel::sql_types::Date),
            quote::quote!(diesel::internal::derives::multiconnection::jiff::civil::Date),
        ),
    ]
    .into_iter()
    .map(|t| generate_to_sql_impls(t, connection_types))
    .map(|p| quote::quote! {diesel::internal::derives::multiconnection::expand_jiff!{#p}});
    to_sql_impls.extend(jiff_impls);

    let mut from_sql_impls = [
        (
            quote::quote!(diesel::sql_types::SmallInt),
            quote::quote!(i16),
        ),
        (
            quote::quote!(diesel::sql_types::Integer),
            quote::quote!(i32),
        ),
        (quote::quote!(diesel::sql_types::BigInt), quote::quote!(i64)),
        (quote::quote!(diesel::sql_types::Double), quote::quote!(f64)),
        (quote::quote!(diesel::sql_types::Float), quote::quote!(f32)),
        (
            quote::quote!(diesel::sql_types::Text),
            quote::quote!(::std::string::String),
        ),
        (
            quote::quote!(diesel::sql_types::Binary),
            quote::quote!(::std::vec::Vec<u8>),
        ),
        (quote::quote!(diesel::sql_types::Bool), quote::quote!(bool)),
    ]
    .into_iter()
    .map(generate_from_sql_impls)
    .collect::<Vec<_>>();
    let numeric_impl = generate_from_sql_impls((
        quote::quote!(diesel::sql_types::Numeric),
        quote::quote!(diesel::internal::derives::multiconnection::bigdecimal::BigDecimal),
    ));
    from_sql_impls.push(quote::quote! {
        diesel::internal::derives::multiconnection::expand_numeric! {#numeric_impl}
    });
    let chrono_impls = [
        (
            quote::quote!(diesel::sql_types::Timestamp),
            quote::quote!(diesel::internal::derives::multiconnection::chrono::NaiveDateTime),
        ),
        (
            quote::quote!(diesel::sql_types::Date),
            quote::quote!(diesel::internal::derives::multiconnection::chrono::NaiveDate),
        ),
        (
            quote::quote!(diesel::sql_types::Time),
            quote::quote!(diesel::internal::derives::multiconnection::chrono::NaiveTime),
        ),
    ]
    .into_iter()
    .map(generate_from_sql_impls)
    .map(|p| {
        quote::quote! {
        diesel::internal::derives::multiconnection::expand_chrono!{#p}}
    });
    from_sql_impls.extend(chrono_impls);

    let time_impls = [
        (
            quote::quote!(diesel::sql_types::Timestamp),
            quote::quote!(diesel::internal::derives::multiconnection::time::PrimitiveDateTime),
        ),
        (
            quote::quote!(diesel::sql_types::Time),
            quote::quote!(diesel::internal::derives::multiconnection::time::Time),
        ),
        (
            quote::quote!(diesel::sql_types::Date),
            quote::quote!(diesel::internal::derives::multiconnection::time::Date),
        ),
    ]
    .into_iter()
    .map(generate_from_sql_impls)
    .map(|p| {
        quote::quote! {
            diesel::internal::derives::multiconnection::expand_time!{ #p }
        }
    });
    from_sql_impls.extend(time_impls);

    let jiff_impls = [
        (
            quote::quote!(diesel::sql_types::Timestamp),
            quote::quote!(diesel::internal::derives::multiconnection::jiff::civil::DateTime),
        ),
        (
            quote::quote!(diesel::sql_types::Time),
            quote::quote!(diesel::internal::derives::multiconnection::jiff::civil::Time),
        ),
        (
            quote::quote!(diesel::sql_types::Date),
            quote::quote!(diesel::internal::derives::multiconnection::jiff::civil::Date),
        ),
    ]
    .into_iter()
    .map(generate_from_sql_impls)
    .map(|p| quote::quote! {diesel::internal::derives::multiconnection::expand_jiff!{#p}});
    from_sql_impls.extend(jiff_impls);

    let into_bind_value_bounds = connection_types.iter().map(|c| {
        let ty = c.ty;
        quote::quote! {
            diesel::serialize::ToSql<ST, <#ty as #conn_backend>::Backend>
        }
    });

    let has_sql_type_bounds = connection_types.iter().map(|c| {
        let ty = c.ty;
        quote::quote! {
            <#ty as #conn_backend>::Backend: diesel::sql_types::HasSqlType<ST>
        }
    });

    let multi_bind_collector_variants = connection_types.iter().map(|c| {
        let ident = c.name;
        let ty = c.ty;
        quote::quote! {
            #ident(<<#ty as #conn_backend>::Backend as diesel::backend::Backend>::BindCollector<'a>)
        }
    });

    let multi_bind_collector_accessor = connection_types.iter().map(|c| {
        let ident = c.name;
        let lower_ident = syn::Ident::new(&c.name.to_string().to_lowercase(), c.name.span());
        let ty = c.ty;
        quote::quote! {
            pub(super) fn #lower_ident(
                &mut self,
            ) -> &mut <<#ty as #conn_backend>::Backend as diesel::backend::Backend>::BindCollector<'a> {
                match self {
                    Self::#ident(bc) => bc,
                    _ => ::core::unreachable!(),
                }
            }

        }

    });

    let push_to_inner_collector = connection_types.iter().map(|c| {
        let ident = c.name;
        let ty = c.ty;
        quote::quote! {
            Self::#ident(bc) => {
                let out = out.inner.expect("This inner value is set via our custom `ToSql` impls");
                let callback = out.push_bound_value_to_collector;
                let value = out.value;
                <_ as PushBoundValueToCollectorDB<<#ty as #conn_backend>::Backend>>::push_bound_value(
                     callback,
                     value,
                     bc,
                     <#ty as #multi_conn_helper>::from_any(metadata_lookup)
                        .expect("We can downcast the metadata lookup to the right type")
                 )?
            }
        }
    });

    let push_null_to_inner_collector = connection_types
        .iter()
        .map(|c| {
            let ident = c.name;
            quote::quote! {
                (Self::#ident(bc), super::backend::MultiTypeMetadata{ #ident: ::core::option::Option::Some(metadata), .. }) => {
                    bc.push_null_value(metadata)?;
                }
            }
        })
        .collect::<Vec<_>>();

    let push_bound_value_super_traits = connection_types
        .iter()
        .map(|c| {
            let ty = c.ty;
            quote::quote! {
                PushBoundValueToCollectorDB<<#ty as #conn_backend>::Backend>
            }
        })
        .collect::<Vec<_>>();

    quote::quote! {
        pub enum MultiBindCollector<'a> {
            #(#multi_bind_collector_variants,)*
        }

        impl<'a> MultiBindCollector<'a> {
            #(#multi_bind_collector_accessor)*

            // Not generic over the bind type: compiled once instead of once per bind type
            fn push_serialized_value(
                &mut self,
                out: multi_connection_impl::bind_collector::BindValue<'a>,
                metadata_lookup: &mut (dyn std::any::Any + 'static),
            ) -> diesel::QueryResult<()> {
                match self {
                    #(#push_to_inner_collector)*
                }
                ::core::result::Result::Ok(())
            }
        }

        trait PushBoundValueToCollectorDB<DB: diesel::backend::Backend> {
            fn push_bound_value<'a: 'b, 'b>(
                &self,
                v: InnerBindValueKind<'a>,
                collector: &mut <DB as diesel::backend::Backend>::BindCollector<'b>,
                lookup: &mut <DB as diesel::sql_types::TypeMetadata>::MetadataLookup,
            ) -> diesel::result::QueryResult<()>;
        }

        struct PushBoundValueToCollectorImpl<ST, T: ?Sized> {
            p: std::marker::PhantomData<(ST, T)>
        }

        // we need to have separate impls for Sized values and str/[u8] as otherwise
        // we need separate impls for `Sized` and `str`/`[u8]` here as
        // we cannot use `Any::downcast_ref` otherwise (which implies `Sized`)
        impl<ST, T, DB> PushBoundValueToCollectorDB<DB> for PushBoundValueToCollectorImpl<ST, T>
        where DB: diesel::backend::Backend
                  + diesel::sql_types::HasSqlType<ST>,
              T: diesel::serialize::ToSql<ST, DB> + 'static,
              ::core::option::Option<T>: diesel::serialize::ToSql<diesel::sql_types::Nullable<ST>, DB> + 'static,
              ST: diesel::sql_types::SqlType,
        {
            fn push_bound_value<'a: 'b, 'b>(
                &self,
                v: InnerBindValueKind<'a>,
                collector: &mut <DB as diesel::backend::Backend>::BindCollector<'b>,
                lookup: &mut <DB as diesel::sql_types::TypeMetadata>::MetadataLookup,
            ) -> diesel::result::QueryResult<()> {
                use diesel::query_builder::BindCollector;
                match v {
                    InnerBindValueKind::Sized(v) => {
                        let v = v.downcast_ref::<T>().expect("We know the type statically here");
                        collector.push_bound_value::<ST, T>(v, lookup)
                    }
                    InnerBindValueKind::Null => {
                        collector.push_bound_value::<diesel::sql_types::Nullable<ST>, ::core::option::Option<T>>(&::core::option::Option::None, lookup)
                    },
                    _ => ::core::unreachable!("We set the value to `InnerBindValueKind::Sized` or `InnerBindValueKind::Null`")
                }
            }
        }

        impl<DB> PushBoundValueToCollectorDB<DB> for PushBoundValueToCollectorImpl<diesel::sql_types::Text, str>
        where DB: diesel::backend::Backend + diesel::sql_types::HasSqlType<diesel::sql_types::Text>,
              str: diesel::serialize::ToSql<diesel::sql_types::Text, DB> + 'static,
        {
            fn push_bound_value<'a: 'b, 'b>(
                &self,
                v: InnerBindValueKind<'a>,
                collector: &mut <DB as diesel::backend::Backend>::BindCollector<'b>,
                lookup: &mut <DB as diesel::sql_types::TypeMetadata>::MetadataLookup,
            ) -> diesel::result::QueryResult<()> {
                use diesel::query_builder::BindCollector;
                if let InnerBindValueKind::Str(v) = v {
                    collector.push_bound_value::<diesel::sql_types::Text, str>(v, lookup)
                } else {
                    ::core::unreachable!("We set the value to `InnerBindValueKind::Str`")
                }
            }
        }

        impl<DB> PushBoundValueToCollectorDB<DB> for PushBoundValueToCollectorImpl<diesel::sql_types::Binary, [u8]>
        where DB: diesel::backend::Backend + diesel::sql_types::HasSqlType<diesel::sql_types::Binary>,
              [u8]: diesel::serialize::ToSql<diesel::sql_types::Binary, DB> + 'static,
        {
            fn push_bound_value<'a: 'b, 'b>(
                &self,
                v: InnerBindValueKind<'a>,
                collector: &mut <DB as diesel::backend::Backend>::BindCollector<'b>,
                lookup: &mut <DB as diesel::sql_types::TypeMetadata>::MetadataLookup,
            ) -> diesel::result::QueryResult<()> {
                use diesel::query_builder::BindCollector;
                if let InnerBindValueKind::Bytes(v) = v {
                    collector.push_bound_value::<diesel::sql_types::Binary, [u8]>(v, lookup)
                } else {
                    ::core::unreachable!("We set the value to `InnerBindValueKind::Binary`")
                }
            }
        }

        trait PushBoundValueToCollector: #(#push_bound_value_super_traits +)* {}

        impl<T> PushBoundValueToCollector for T
        where T: #(#push_bound_value_super_traits + )* {}

        #[derive(::core::default::Default)]
        pub struct BindValue<'a> {
            // we use an option here to initialize an "empty"
            // as part of the `BindCollector` impl below
            inner: ::core::option::Option<InnerBindValue<'a>>
        }

        struct InnerBindValue<'a> {
            value: InnerBindValueKind<'a>,
            push_bound_value_to_collector: &'static dyn PushBoundValueToCollector
        }

        enum InnerBindValueKind<'a> {
            Sized(&'a (dyn std::any::Any + std::marker::Send + std::marker::Sync)),
            Str(&'a str),
            Bytes(&'a [u8]),
            Null,
        }

        impl<'a> ::core::convert::From<(diesel::sql_types::Text, &'a str)> for BindValue<'a> {
            fn from((_, v): (diesel::sql_types::Text, &'a str)) -> Self {
                Self {
                    inner: ::core::option::Option::Some(InnerBindValue{
                        value: InnerBindValueKind::Str(v),
                        push_bound_value_to_collector: &PushBoundValueToCollectorImpl {
                            p: std::marker::PhantomData::<(diesel::sql_types::Text, str)>
                        }
                    })
                }
            }
        }

        impl<'a> ::core::convert::From<(diesel::sql_types::Binary, &'a [u8])> for BindValue<'a> {
            fn from((_, v): (diesel::sql_types::Binary, &'a [u8])) -> Self {
                Self {
                    inner: ::core::option::Option::Some(InnerBindValue {
                        value: InnerBindValueKind::Bytes(v),
                        push_bound_value_to_collector: &PushBoundValueToCollectorImpl {
                            p: std::marker::PhantomData::<(diesel::sql_types::Binary, [u8])>
                        }
                    })
                }
            }
        }

        impl<'a, T, ST> ::core::convert::From<(ST, &'a T)> for BindValue<'a>
        where
            T: std::any::Any #(+ #into_bind_value_bounds)* + ::core::marker::Send + ::core::marker::Sync + 'static,
            ST: ::core::marker::Send + diesel::sql_types::SqlType<IsNull = diesel::sql_types::is_nullable::NotNull> + 'static,
            #(#has_sql_type_bounds,)*
        {
            fn from((_, v): (ST, &'a T)) -> Self {
                Self {
                    inner: ::core::option::Option::Some(InnerBindValue{
                        value: InnerBindValueKind::Sized(v),
                        push_bound_value_to_collector: &PushBoundValueToCollectorImpl {
                            p: std::marker::PhantomData::<(ST, T)>
                        }
                    })
                }
            }
        }

        impl<'a> diesel::query_builder::BindCollector<'a, MultiBackend> for MultiBindCollector<'a> {
            type Buffer = multi_connection_impl::bind_collector::BindValue<'a>;

            fn push_bound_value<T, U>(
                &mut self,
                bind: &'a U,
                metadata_lookup: &mut (dyn std::any::Any + 'static),
            ) -> diesel::QueryResult<()>
            where
                MultiBackend: diesel::sql_types::HasSqlType<T>,
                U: diesel::serialize::ToSql<T, MultiBackend> + ?Sized + 'a,
            {
                let out = {
                    let out = multi_connection_impl::bind_collector::BindValue::default();
                    let mut out =
                        diesel::serialize::Output::<MultiBackend>::new(out, metadata_lookup);
                    let bind_is_null = bind.to_sql(&mut out).map_err(diesel::result::Error::SerializationError)?;
                    if ::core::matches!(bind_is_null, diesel::serialize::IsNull::Yes) {
                        // nulls are special and need a special handling because
                        // there is a wildcard `ToSql` impl in diesel. That means we won't
                        // set the `inner` field of `BindValue` to something for the `None`
                        // case. Therefore we need to handle that explicitly here.
                        //
                        let metadata = <MultiBackend as diesel::sql_types::HasSqlType<T>>::metadata(metadata_lookup);
                        return diesel::query_builder::BindCollector::push_null_value(self, metadata);
                    } else {
                        out.into_inner()
                    }
                };
                self.push_serialized_value(out, metadata_lookup)
            }

            fn push_null_value(&mut self, metadata: super::backend::MultiTypeMetadata) -> diesel::QueryResult<()> {
                match (self, metadata) {
                    #(#push_null_to_inner_collector)*
                    _ => ::core::unreachable!("We have matching metadata"),
                }
                ::core::result::Result::Ok(())
            }
        }

        #(#to_sql_impls)*
        #(#from_sql_impls)*

        impl<T, ST> diesel::internal::derives::multiconnection::EnumMapping<super::MultiBackend> for diesel::internal::derives::multiconnection::IntMapping<T, ST>
        where
             ST: ::core::default::Default,
             T: diesel::deserialize::FromSql<ST, super::MultiBackend> + 'static + diesel::internal::derives::multiconnection::IntegerMappingHelper,
             for<'a> BindValue<'a>: ::core::convert::From<(ST, &'a T)>,
             i128: ::core::convert::TryFrom<T, Error: ::core::fmt::Display>,
        {
            fn map_to_database_value<'b>(
                output: &mut diesel::serialize::Output<'b, '_, super::MultiBackend>,
                variant: &'static diesel::internal::derives::multiconnection::EnumVariant,
            ) -> diesel::serialize::Result {
                let v = <T as diesel::internal::derives::multiconnection::IntegerMappingHelper>::as_ref(&variant.discriminant)?;
                output.set_value((ST::default(), v));
                ::core::result::Result::Ok(diesel::serialize::IsNull::No)
            }

            fn map_from_database_value(
                raw: <super::MultiBackend as diesel::backend::Backend>::RawValue<'_>,
                type_name: &'static str,
                variants: &'static [diesel::internal::derives::multiconnection::EnumVariant],
            ) -> diesel::deserialize::Result<usize> {
                let i = <T as diesel::deserialize::FromSql<ST, super::MultiBackend>>::from_sql(raw)?;
                Self::from_discriminant(type_name, variants, i)
            }
        }

        impl diesel::internal::derives::multiconnection::EnumMapping<super::MultiBackend> for diesel::internal::derives::multiconnection::StringMapping {
            fn map_to_database_value<'b>(
                output: &mut diesel::serialize::Output<'b, '_, super::MultiBackend>,
                variant: &'static diesel::internal::derives::multiconnection::EnumVariant,
            ) -> diesel::serialize::Result {
                <&str as diesel::serialize::ToSql<diesel::sql_types::Text, super::MultiBackend>>::to_sql(
                    &variant.sql_name,
                    output,
                )
            }

            fn map_from_database_value(
                raw: <super::MultiBackend as diesel::backend::Backend>::RawValue<'_>,
                type_name: &'static str,
                variants: &'static [diesel::internal::derives::multiconnection::EnumVariant],
            ) -> diesel::deserialize::Result<usize> {
                let s = <::std::string::String as diesel::deserialize::FromSql<diesel::sql_types::Text, super::MultiBackend>>::from_sql(raw)?;
                Self::from_variant_name(type_name, variants, &s)
            }
        }

    }
}

fn generate_has_sql_type_impls(sql_type: TokenStream) -> TokenStream {
    quote::quote! {
        impl diesel::sql_types::HasSqlType<#sql_type> for super::MultiBackend {
            fn metadata(lookup: &mut Self::MetadataLookup) -> Self::TypeMetadata {
                Self::lookup_sql_type::<#sql_type>(lookup)
            }
        }
    }
}

fn generate_from_sql_impls((sql_type, tpe): (TokenStream, TokenStream)) -> TokenStream {
    quote::quote! {
        impl diesel::deserialize::FromSql<#sql_type, super::MultiBackend> for #tpe {
            fn from_sql(
                bytes: <super::MultiBackend as diesel::backend::Backend>::RawValue<'_>,
            ) -> diesel::deserialize::Result<Self> {
                bytes.from_sql::<Self, #sql_type>()
            }
        }

    }
}

fn generate_to_sql_impls(
    (sql_type, tpe): (TokenStream, TokenStream),
    _connection_types: &[ConnectionVariant],
) -> TokenStream {
    quote::quote! {
        impl diesel::serialize::ToSql<#sql_type, super::MultiBackend> for #tpe {
            fn to_sql<'b>(
                &'b self,
                out: &mut diesel::serialize::Output<'b, '_, super::MultiBackend>,
            ) -> diesel::serialize::Result {
                out.set_value((#sql_type, self));
                ::core::result::Result::Ok(diesel::serialize::IsNull::No)
            }
        }
    }
}

fn generate_queryfragment_impls(
    trait_def: TokenStream,
    query_fragment_bounds: &[TokenStream],
) -> TokenStream {
    quote::quote! {
        impl #trait_def
        where
            Self: #(#query_fragment_bounds+)*
        {
            fn walk_ast<'b>(
                &'b self,
                pass: diesel::query_builder::AstPass<'_, 'b, MultiBackend>,
            ) -> diesel::QueryResult<()> {
                super::backend::MultiBackend::walk_variant_ast(self, pass)
            }
        }
    }
}

fn generate_querybuilder(
    connection_types: &[ConnectionVariant],
    conn_backend: &TokenStream,
) -> TokenStream {
    let variants = connection_types.iter().map(|c| {
        let ident = c.name;
        let ty = c.ty;
        quote::quote! {
            #ident(<<#ty as #conn_backend>::Backend as diesel::backend::Backend>::QueryBuilder)
        }
    });

    let push_sql_impl = connection_types.iter().map(|c| {
        let ident = c.name;
        quote::quote! {
            Self::#ident(q) => q.push_sql(sql)
        }
    });

    let push_identifier_impl = connection_types.iter().map(|c| {
        let ident = c.name;
        quote::quote! {
            Self::#ident(q) => q.push_identifier(identifier)
        }
    });

    let push_bind_param_impl = connection_types.iter().map(|c| {
        let ident = c.name;
        quote::quote! {
            Self::#ident(q) => q.push_bind_param()
        }
    });

    let push_bind_param_value_only_impl = connection_types.iter().map(|c| {
        let ident = c.name;
        quote::quote! {
            Self::#ident(q) => q.push_bind_param_value_only()
        }
    });

    let finish_impl = connection_types.iter().map(|c| {
        let ident = c.name;
        quote::quote! {
            Self::#ident(q) => q.finish()
        }
    });

    let into_variant_functions = connection_types.iter().map(|c|{
        let ty = c.ty;
        let ident = c.name;
        let lower_ident = syn::Ident::new(&ident.to_string().to_lowercase(), ident.span());
        quote::quote! {
            pub(super) fn #lower_ident(&mut self) -> &mut <<#ty as #conn_backend>::Backend as diesel::backend::Backend>::QueryBuilder {
                match self {
                    Self::#ident(qb) => qb,
                    _ => ::core::unreachable!(),
                }
            }
        }
    });

    let query_fragment_bounds = connection_types
        .iter()
        .map(|c| {
            let ty = c.ty;
            quote::quote! {
                diesel::query_builder::QueryFragment<<#ty as #conn_backend>::Backend>
            }
        })
        .collect::<Vec<_>>();

    let duplicate_query_builder = connection_types.iter().map(|c| {
        let ident = c.name;
        quote::quote! {
            Self::#ident(_) => Self::#ident(::core::default::Default::default())
        }
    });

    let query_fragment = quote::quote! {
        diesel::query_builder::QueryFragment<super::backend::MultiBackend>
    };

    let query_fragment_impls = IntoIterator::into_iter([
        quote::quote!{
            <L, O> #query_fragment for diesel::internal::derives::multiconnection::LimitOffsetClause<L, O>
        },
        quote::quote! {
            <L, R> diesel::query_builder::QueryFragment<super::backend::MultiBackend, super::backend::MultiConcatClauseSyntax>
                for diesel::internal::derives::multiconnection::Concat<L, R>
        },
        quote::quote! {
            <T, U> diesel::query_builder::QueryFragment<super::backend::MultiBackend, super::backend::MultiArrayComparisonSyntax>
                for diesel::internal::derives::multiconnection::array_comparison::In<T, U>
        },
        quote::quote! {
            <T, U> diesel::query_builder::QueryFragment<super::backend::MultiBackend, super::backend::MultiArrayComparisonSyntax>
                for diesel::internal::derives::multiconnection::array_comparison::NotIn<T, U>
        },
        quote::quote! {
            <ST, I> diesel::query_builder::QueryFragment<super::backend::MultiBackend, super::backend::MultiArrayComparisonSyntax>
                for diesel::internal::derives::multiconnection::array_comparison::Many<ST, I>
        },
        quote::quote! {
            <T> diesel::query_builder::QueryFragment<super::backend::MultiBackend, super::backend::MultiExistsSyntax>
                for diesel::internal::derives::multiconnection::Exists<T>
        },
        quote::quote! {
            diesel::query_builder::QueryFragment<super::backend::MultiBackend, super::backend::MultiEmptyFromClauseSyntax>
                for diesel::internal::derives::multiconnection::NoFromClause
        },
        quote::quote! {
            diesel::query_builder::QueryFragment<super::backend::MultiBackend, super::backend::MultiDefaultValueClauseForInsert>
                for diesel::internal::derives::multiconnection::DefaultValues
        },
        quote::quote! {
            <Expr> diesel::query_builder::QueryFragment<super::backend::MultiBackend, super::backend::MultiReturningClause>
                for diesel::internal::derives::multiconnection::ReturningClause<Expr>
        },
        quote::quote! {
            <Expr> diesel::query_builder::QueryFragment<super::backend::MultiBackend, super::backend::MultiInsertWithDefaultKeyword>
                for diesel::insertable::DefaultableColumnInsertValue<Expr>
        },
        quote::quote! {
            <Tab, V, QId, const HAS_STATIC_QUERY_ID: bool> diesel::query_builder::QueryFragment<super::backend::MultiBackend, super::backend::MultiBatchInsertSupport>
                for diesel::internal::derives::multiconnection::BatchInsert<V, Tab, QId, HAS_STATIC_QUERY_ID>
        },
        quote::quote! {
            <I, C, PK, Tab> diesel::query_builder::QueryFragment<super::backend::MultiBackend, super::backend::MultiBatchUpdateSupport>
                for diesel::internal::derives::multiconnection::BatchUpdate<I, C, PK, Tab>
        },
        quote::quote! {
            <S> diesel::query_builder::QueryFragment<super::backend::MultiBackend, super::backend::MultiAliasSyntax>
                for diesel::query_source::Alias<S>
        },
    ])
    .map(|t| generate_queryfragment_impls(t, &query_fragment_bounds));

    let insert_values_impl_variants = connection_types.iter().map(|c| {
        let ident = c.name;
        let lower_ident = syn::Ident::new(&ident.to_string().to_lowercase(), c.name.span());
        let lookup_fn = quote::format_ident!("lookup_{}", lower_ident);
        let ty = c.ty;
        quote::quote! {
            super::backend::MultiBackend::#ident(_) => {
                <Self as diesel::insertable::InsertValues<<#ty as #conn_backend>::Backend, Col::Table>>::column_names(
                    &self,
                    out.cast_database(
                        super::bind_collector::MultiBindCollector::#lower_ident,
                        super::query_builder::MultiQueryBuilder::#lower_ident,
                        super::backend::MultiBackend::#lower_ident,
                        super::backend::#lookup_fn,
                    ),
                )
            }
        }
    });

    let insert_values_backend_bounds = connection_types.iter().map(|c| {
        let ty = c.ty;
        quote::quote! {
            diesel::insertable::DefaultableColumnInsertValue<diesel::insertable::ColumnInsertValue<Col, Expr>>: diesel::insertable::InsertValues<<#ty as #conn_backend>::Backend, Col::Table>
        }
    });

    quote::quote! {
        pub enum MultiQueryBuilder {
            #(#variants,)*
        }

        impl MultiQueryBuilder {
            pub(super) fn duplicate(&self) -> Self {
                match self {
                    #(#duplicate_query_builder,)*
                }
            }
        }

        impl MultiQueryBuilder {
            #(#into_variant_functions)*
        }

        impl diesel::query_builder::QueryBuilder<super::MultiBackend> for MultiQueryBuilder {
            fn push_sql(&mut self, sql: &str) {
                match self {
                    #(#push_sql_impl,)*
                }
            }

            fn push_identifier(&mut self, identifier: &str) -> diesel::QueryResult<()> {
                match self {
                    #(#push_identifier_impl,)*
                }
            }

            fn push_bind_param(&mut self) {
                match self {
                    #(#push_bind_param_impl,)*
                }
            }

            fn push_bind_param_value_only(&mut self) {
                match self {
                    #(#push_bind_param_value_only_impl,)*
                }
            }

            fn finish(self) -> ::std::string::String {
                match self {
                    #(#finish_impl,)*
                }
            }
        }

        #(#query_fragment_impls)*

        impl<F, S, D, W, O, LOf, G, H, LC>
            diesel::query_builder::QueryFragment<
                super::backend::MultiBackend,
                super::backend::MultiSelectStatementSyntax,
            >
            for diesel::internal::derives::multiconnection::SelectStatement<
                F,
                S,
                D,
                W,
                O,
                LOf,
                G,
                H,
                LC,
            >
        where
            S: diesel::query_builder::QueryFragment<super::backend::MultiBackend>,
            F: diesel::query_builder::QueryFragment<super::backend::MultiBackend>,
            D: diesel::query_builder::QueryFragment<super::backend::MultiBackend>,
            W: diesel::query_builder::QueryFragment<super::backend::MultiBackend>,
            O: diesel::query_builder::QueryFragment<super::backend::MultiBackend>,
            LOf: diesel::query_builder::QueryFragment<super::backend::MultiBackend>,
            G: diesel::query_builder::QueryFragment<super::backend::MultiBackend>,
            H: diesel::query_builder::QueryFragment<super::backend::MultiBackend>,
            LC: diesel::query_builder::QueryFragment<super::backend::MultiBackend>,
        {
            fn walk_ast<'b>(
                &'b self,
                mut out: diesel::query_builder::AstPass<'_, 'b, MultiBackend>,
            ) -> diesel::QueryResult<()> {
                use diesel::internal::derives::multiconnection::SelectStatementAccessor;

                out.push_sql("SELECT ");
                self.distinct_clause().walk_ast(out.reborrow())?;
                self.select_clause().walk_ast(out.reborrow())?;
                self.from_clause().walk_ast(out.reborrow())?;
                self.where_clause().walk_ast(out.reborrow())?;
                self.group_by_clause().walk_ast(out.reborrow())?;
                self.having_clause().walk_ast(out.reborrow())?;
                self.order_clause().walk_ast(out.reborrow())?;
                self.limit_offset_clause().walk_ast(out.reborrow())?;
                self.locking_clause().walk_ast(out.reborrow())?;
                ::core::result::Result::Ok(())
            }
        }

        impl<'a, ST, QS, GB>
            diesel::query_builder::QueryFragment<
            super::backend::MultiBackend,
            super::backend::MultiSelectStatementSyntax,
        >
            for diesel::internal::derives::multiconnection::BoxedSelectStatement<
                'a,
                ST,
                QS,
                super::backend::MultiBackend,
                GB,
            >
        where
            QS: diesel::query_builder::QueryFragment<super::backend::MultiBackend>
        {
            fn walk_ast<'b>(
                &'b self,
                pass: diesel::query_builder::AstPass<'_, 'b, MultiBackend>,
            ) -> diesel::QueryResult<()> {
                use diesel::internal::derives::multiconnection::BoxedQueryHelper;
                self.build_query(pass, |where_clause, pass| where_clause.walk_ast(pass))
            }
        }

        impl<T, U, V> diesel::query_builder::QueryFragment<super::backend::MultiBackend, super::backend::MultiUpdateStatementSyntax>
            for diesel::internal::derives::multiconnection::UpdateStatement<T, U, V>
            where
                T: diesel::query_source::Table,
                T::FromClause: diesel::query_builder::QueryFragment<super::backend::MultiBackend>,
                U: diesel::query_builder::QueryFragment<super::backend::MultiBackend>,
                V: diesel::query_builder::QueryFragment<super::backend::MultiBackend>,
        {
            fn walk_ast<'b>(
                &'b self,
                mut pass: diesel::query_builder::AstPass<'_, 'b, MultiBackend>,
            ) -> diesel::QueryResult<()> {
                use diesel::internal::derives::multiconnection::UpdateStatementAccessor;

                pass.push_sql("UPDATE ");
                self.from_clause().walk_ast(pass.reborrow())?;
                self.set_clause().walk_ast(pass.reborrow())?;
                self.values().walk_ast(pass.reborrow())?;
                self.where_clause().walk_ast(pass.reborrow())?;
                Ok(())
            }
        }

        impl<T, U> diesel::query_builder::QueryFragment<super::backend::MultiBackend, super::backend::MultiInsertStatementSyntax>
            for diesel::internal::derives::multiconnection::InsertStatement<T, U>
            where
                T: diesel::query_source::Table,
                T::FromClause: diesel::query_builder::QueryFragment<super::backend::MultiBackend>,
                U: diesel::query_builder::QueryFragment<super::backend::MultiBackend>,
        {
            fn walk_ast<'b>(
                &'b self,
                mut pass: diesel::query_builder::AstPass<'_, 'b, MultiBackend>,
            ) -> diesel::QueryResult<()> {
                use diesel::internal::derives::multiconnection::InsertStatementAccessor;

                pass.push_sql("INSERT INTO ");
                self.into_clause().walk_ast(pass.reborrow())?;
                pass.push_sql(" ");
                self.records().walk_ast(pass.reborrow())?;
                Ok(())
            }
        }

        impl diesel::query_builder::QueryFragment<super::backend::MultiBackend>
            for diesel::internal::derives::multiconnection::BoxedLimitOffsetClause<
                '_,
                super::backend::MultiBackend,
            >
        {
            fn walk_ast<'b>(
                &'b self,
                mut pass: diesel::query_builder::AstPass<'_, 'b, MultiBackend>,
            ) -> diesel::QueryResult<()> {
                if let ::core::option::Option::Some(limit) = &self.limit {
                    limit.walk_ast(pass.reborrow())?;
                }
                if let ::core::option::Option::Some(offset) = &self.offset {
                    offset.walk_ast(pass.reborrow())?;
                }
                ::core::result::Result::Ok(())
            }
        }

        impl<'a> diesel::query_builder::IntoBoxedClause<'a, super::multi_connection_impl::backend::MultiBackend>
            for diesel::internal::derives::multiconnection::LimitOffsetClause<diesel::internal::derives::multiconnection::NoLimitClause, diesel::internal::derives::multiconnection::NoOffsetClause>
        {
            type BoxedClause = diesel::internal::derives::multiconnection::BoxedLimitOffsetClause<'a, super::multi_connection_impl::backend::MultiBackend>;

            fn into_boxed(self) -> Self::BoxedClause {
                diesel::internal::derives::multiconnection::BoxedLimitOffsetClause {
                    limit: ::core::option::Option::None,
                    offset: ::core::option::Option::None,
                }
            }
        }
        impl<'a, L> diesel::query_builder::IntoBoxedClause<'a, super::multi_connection_impl::backend::MultiBackend>
            for diesel::internal::derives::multiconnection::LimitOffsetClause<diesel::internal::derives::multiconnection::LimitClause<L>, diesel::internal::derives::multiconnection::NoOffsetClause>
        where diesel::internal::derives::multiconnection::LimitClause<L>: diesel::query_builder::QueryFragment<super::backend::MultiBackend> + ::core::marker::Send + 'static,
        {
            type BoxedClause = diesel::internal::derives::multiconnection::BoxedLimitOffsetClause<'a, super::multi_connection_impl::backend::MultiBackend>;
            fn into_boxed(self) -> Self::BoxedClause {
                diesel::internal::derives::multiconnection::BoxedLimitOffsetClause {
                    limit: ::core::option::Option::Some(::std::boxed::Box::new(self.limit_clause)),
                    offset: ::core::option::Option::None,
                }
            }
        }
        impl<'a, O> diesel::query_builder::IntoBoxedClause<'a, super::multi_connection_impl::backend::MultiBackend>
            for diesel::internal::derives::multiconnection::LimitOffsetClause<diesel::internal::derives::multiconnection::NoLimitClause, diesel::internal::derives::multiconnection::OffsetClause<O>>
        where diesel::internal::derives::multiconnection::OffsetClause<O>: diesel::query_builder::QueryFragment<super::backend::MultiBackend> + ::core::marker::Send + 'static,

        {
            type BoxedClause = diesel::internal::derives::multiconnection::BoxedLimitOffsetClause<'a, super::multi_connection_impl::backend::MultiBackend>;
            fn into_boxed(self) -> Self::BoxedClause {
                diesel::internal::derives::multiconnection::BoxedLimitOffsetClause {
                    limit: ::core::option::Option::None,
                    offset: ::core::option::Option::Some(::std::boxed::Box::new(self.offset_clause)),
                }
            }
        }
        impl<'a, L, O> diesel::query_builder::IntoBoxedClause<'a, super::multi_connection_impl::backend::MultiBackend>
            for diesel::internal::derives::multiconnection::LimitOffsetClause<diesel::internal::derives::multiconnection::LimitClause<L>, diesel::internal::derives::multiconnection::OffsetClause<O>>
        where diesel::internal::derives::multiconnection::LimitClause<L>: diesel::query_builder::QueryFragment<super::backend::MultiBackend> + ::core::marker::Send + 'static,
              diesel::internal::derives::multiconnection::OffsetClause<O>: diesel::query_builder::QueryFragment<super::backend::MultiBackend> + ::core::marker::Send + 'static,
        {
            type BoxedClause = diesel::internal::derives::multiconnection::BoxedLimitOffsetClause<'a, super::multi_connection_impl::backend::MultiBackend>;
            fn into_boxed(self) -> Self::BoxedClause {
                diesel::internal::derives::multiconnection::BoxedLimitOffsetClause {
                    limit: ::core::option::Option::Some(::std::boxed::Box::new(self.limit_clause)),
                    offset: ::core::option::Option::Some(::std::boxed::Box::new(self.offset_clause)),
                }
            }
        }

        impl<'a, ST, QS, GB>
            diesel::query_builder::QueryFragment<
            super::backend::MultiBackend,
            super::backend::MultiSelectStatementSyntax,
        >
            for diesel::internal::derives::multiconnection::BoxedCloneSelectStatement<
                'a,
                ST,
                QS,
                super::backend::MultiBackend,
                GB,
            >
        where
            QS: diesel::query_builder::QueryFragment<super::backend::MultiBackend>
        {
            fn walk_ast<'b>(
                &'b self,
                pass: diesel::query_builder::AstPass<'_, 'b, MultiBackend>,
            ) -> diesel::QueryResult<()> {
                use diesel::internal::derives::multiconnection::BoxedCloneQueryHelper;
                self.build_query(pass, |where_clause, pass| where_clause.walk_ast(pass))
            }
        }

        impl diesel::query_builder::QueryFragment<super::backend::MultiBackend>
            for diesel::internal::derives::multiconnection::BoxedCloneLimitOffsetClause<
                '_,
                super::backend::MultiBackend,
            >
        {
            fn walk_ast<'b>(
                &'b self,
                mut pass: diesel::query_builder::AstPass<'_, 'b, MultiBackend>,
            ) -> diesel::QueryResult<()> {
                if let ::core::option::Option::Some(limit) = &self.limit {
                    limit.walk_ast(pass.reborrow())?;
                }
                if let ::core::option::Option::Some(offset) = &self.offset {
                    offset.walk_ast(pass.reborrow())?;
                }
                ::core::result::Result::Ok(())
            }
        }

        impl<'a> diesel::query_builder::IntoBoxedCloneClause<'a, super::multi_connection_impl::backend::MultiBackend>
            for diesel::internal::derives::multiconnection::LimitOffsetClause<diesel::internal::derives::multiconnection::NoLimitClause, diesel::internal::derives::multiconnection::NoOffsetClause>
        {
            type BoxedCloneClause = diesel::internal::derives::multiconnection::BoxedCloneLimitOffsetClause<'a, super::multi_connection_impl::backend::MultiBackend>;

            fn into_boxed_clone(self) -> Self::BoxedCloneClause {
                diesel::internal::derives::multiconnection::BoxedCloneLimitOffsetClause {
                    limit: ::core::option::Option::None,
                    offset: ::core::option::Option::None,
                }
            }
        }
        impl<'a, L> diesel::query_builder::IntoBoxedCloneClause<'a, super::multi_connection_impl::backend::MultiBackend>
            for diesel::internal::derives::multiconnection::LimitOffsetClause<diesel::internal::derives::multiconnection::LimitClause<L>, diesel::internal::derives::multiconnection::NoOffsetClause>
        where diesel::internal::derives::multiconnection::LimitClause<L>: diesel::query_builder::QueryFragment<super::backend::MultiBackend> + ::core::marker::Send + ::core::marker::Sync + 'static,
        {
            type BoxedCloneClause = diesel::internal::derives::multiconnection::BoxedCloneLimitOffsetClause<'a, super::multi_connection_impl::backend::MultiBackend>;
            fn into_boxed_clone(self) -> Self::BoxedCloneClause {
                diesel::internal::derives::multiconnection::BoxedCloneLimitOffsetClause {
                    limit: ::core::option::Option::Some(std::sync::Arc::new(self.limit_clause)),
                    offset: ::core::option::Option::None,
                }
            }
        }
        impl<'a, O> diesel::query_builder::IntoBoxedCloneClause<'a, super::multi_connection_impl::backend::MultiBackend>
            for diesel::internal::derives::multiconnection::LimitOffsetClause<diesel::internal::derives::multiconnection::NoLimitClause, diesel::internal::derives::multiconnection::OffsetClause<O>>
        where diesel::internal::derives::multiconnection::OffsetClause<O>: diesel::query_builder::QueryFragment<super::backend::MultiBackend> + ::core::marker::Send + ::core::marker::Sync + 'static,

        {
            type BoxedCloneClause = diesel::internal::derives::multiconnection::BoxedCloneLimitOffsetClause<'a, super::multi_connection_impl::backend::MultiBackend>;
            fn into_boxed_clone(self) -> Self::BoxedCloneClause {
                diesel::internal::derives::multiconnection::BoxedCloneLimitOffsetClause {
                    limit: ::core::option::Option::None,
                    offset: ::core::option::Option::Some(std::sync::Arc::new(self.offset_clause)),
                }
            }
        }
        impl<'a, L, O> diesel::query_builder::IntoBoxedCloneClause<'a, super::multi_connection_impl::backend::MultiBackend>
            for diesel::internal::derives::multiconnection::LimitOffsetClause<diesel::internal::derives::multiconnection::LimitClause<L>, diesel::internal::derives::multiconnection::OffsetClause<O>>
        where L: diesel::query_builder::QueryFragment<super::backend::MultiBackend> + ::core::marker::Send + ::core::marker::Sync + 'a,
              O: diesel::query_builder::QueryFragment<super::backend::MultiBackend> + ::core::marker::Send + ::core::marker::Sync + 'a,
              diesel::internal::derives::multiconnection::LimitClause<L>: diesel::query_builder::QueryFragment<super::backend::MultiBackend>,
              diesel::internal::derives::multiconnection::OffsetClause<O>: diesel::query_builder::QueryFragment<super::backend::MultiBackend>,
        {
            type BoxedCloneClause = diesel::internal::derives::multiconnection::BoxedCloneLimitOffsetClause<'a, super::multi_connection_impl::backend::MultiBackend>;
            fn into_boxed_clone(self) -> Self::BoxedCloneClause {
                diesel::internal::derives::multiconnection::BoxedCloneLimitOffsetClause {
                    limit: ::core::option::Option::Some(std::sync::Arc::new(self.limit_clause)),
                    offset: ::core::option::Option::Some(std::sync::Arc::new(self.offset_clause)),
                }
            }
        }

        impl<Col, Expr> diesel::insertable::InsertValues<super::multi_connection_impl::backend::MultiBackend, Col::Table>
            for diesel::insertable::DefaultableColumnInsertValue<diesel::insertable::ColumnInsertValue<Col, Expr>>
        where
            Col: diesel::prelude::Column,
            Expr: diesel::prelude::Expression<SqlType = Col::SqlType>,
            Expr: diesel::prelude::AppearsOnTable<diesel::internal::derives::multiconnection::NoFromClause>,
            Self: diesel::query_builder::QueryFragment<super::multi_connection_impl::backend::MultiBackend>,
            #(#insert_values_backend_bounds,)*
        {
            fn column_names(
                &self,
                mut out: diesel::query_builder::AstPass<'_, '_, super::multi_connection_impl::backend::MultiBackend>
            ) -> diesel::QueryResult<()> {
                use diesel::internal::derives::multiconnection::AstPassHelper;

                match out.backend() {
                    #(#insert_values_impl_variants,)*
                }
            }
        }
    }
}

fn generate_backend(connection_types: &[ConnectionVariant], helper: &MultiHelper) -> TokenStream {
    let MultiHelper {
        multi_conn_helper,
        conn_backend,
        ..
    } = helper;
    let backend_variants = connection_types.iter().map(|c| {
        let ident = c.name;
        let ty = c.ty;
        quote::quote! {
            #ident(<#ty as #conn_backend>::Backend)
        }
    });

    let value_variants = connection_types.iter().map(|c| {
        let ident = c.name;
        let ty = c.ty;
        quote::quote! {
            #ident(<<#ty as #conn_backend>::Backend as diesel::backend::Backend>::RawValue<'a>)
        }
    });

    let type_metadata_variants = connection_types.iter().map(|c| {
        let ident = c.name;
        let ty = c.ty;
        quote::quote! {
            pub(super) #ident: ::core::option::Option<<<#ty as #conn_backend>::Backend as diesel::sql_types::TypeMetadata>::TypeMetadata>
        }
    });

    let has_sql_type_impls = [
        quote::quote!(diesel::sql_types::SmallInt),
        quote::quote!(diesel::sql_types::Integer),
        quote::quote!(diesel::sql_types::BigInt),
        quote::quote!(diesel::sql_types::Double),
        quote::quote!(diesel::sql_types::Float),
        quote::quote!(diesel::sql_types::Text),
        quote::quote!(diesel::sql_types::Binary),
        quote::quote!(diesel::sql_types::Date),
        quote::quote!(diesel::sql_types::Time),
        quote::quote!(diesel::sql_types::Timestamp),
        quote::quote!(diesel::sql_types::Bool),
        quote::quote!(diesel::sql_types::Numeric),
    ]
    .into_iter()
    .map(generate_has_sql_type_impls);

    let into_variant_functions = connection_types.iter().map(|c| {
        let ty = c.ty;
        let ident = c.name;
        let lower_ident = syn::Ident::new(&ident.to_string().to_lowercase(), ident.span());
        quote::quote! {
            pub(super) fn #lower_ident(&self) -> &<#ty as #conn_backend>::Backend {
                match self {
                    Self::#ident(b) => b,
                    _ => ::core::unreachable!(),
                }
            }
        }
    });

    let from_sql_match_arms = connection_types.iter().map(|v| {
        let ident = v.name;
        let ty = v.ty;
        quote::quote!{
            Self::#ident(b) => {
                <T as diesel::deserialize::FromSql<ST, <#ty as #conn_backend>::Backend>>::from_sql(b)
            }
        }
    });

    let backend_from_sql_bounds = connection_types.iter().map(|v| {
        let ty = v.ty;
        quote::quote! {
            T: diesel::deserialize::FromSql<ST, <#ty as #conn_backend>::Backend>
        }
    });

    let query_fragment_impl_variants = connection_types.iter().map(|c| {
        let ident = c.name;
        let lower_ident = syn::Ident::new(&ident.to_string().to_lowercase(), c.name.span());
        let lookup_fn = quote::format_ident!("lookup_{}", lower_ident);
        let ty = c.ty;
        quote::quote! {
            super::backend::MultiBackend::#ident(_) => {
                <T as diesel::query_builder::QueryFragment<<#ty as #conn_backend>::Backend>>::walk_ast(
                    ast_node,
                    pass.cast_database(
                        super::bind_collector::MultiBindCollector::#lower_ident,
                        super::query_builder::MultiQueryBuilder::#lower_ident,
                        super::backend::MultiBackend::#lower_ident,
                        super::backend::#lookup_fn,
                    ),
                )
            }
        }
    });

    let query_fragment_impl_bounds = connection_types.iter().map(|c| {
        let ty = c.ty;

        quote::quote! {
            T: diesel::query_builder::QueryFragment<<#ty as #conn_backend>::Backend>
        }
    });

    let lookup_impl = connection_types.iter().map(|v| {
        let name = v.name;
        let ty = v.ty;

        quote::quote!{
            if let ::core::option::Option::Some(lookup) = <#ty as #multi_conn_helper>::from_any(lookup) {
                ret.#name = ::core::option::Option::Some(<<#ty as #conn_backend>::Backend as diesel::sql_types::HasSqlType<ST>>::metadata(lookup));
            }
        }

    });

    // One conversion function per backend. A closure written inside the generic
    // `walk_variant_ast` would be a new type for every `T`, and with it every
    // `cast_database` call would be instantiated again.
    let lookup_fns = connection_types.iter().map(|c| {
        let ty = c.ty;
        let lookup_fn = quote::format_ident!("lookup_{}", c.name.to_string().to_lowercase());
        quote::quote! {
            pub(super) fn #lookup_fn<'a>(
                l: &'a mut (dyn std::any::Any + 'static),
            ) -> &'a mut <<#ty as #conn_backend>::Backend as diesel::sql_types::TypeMetadata>::MetadataLookup {
                <#ty as #multi_conn_helper>::from_any(l)
                    .expect("It's possible to downcast the metadata lookup type to the correct type")
            }
        }
    });

    let lookup_sql_type_bounds = connection_types.iter().map(|c| {
        let ty = c.ty;
        quote::quote! {
            <#ty as #conn_backend>::Backend: diesel::sql_types::HasSqlType<ST>
        }
    });

    quote::quote! {
        pub enum MultiBackend {
            #(#backend_variants,)*
        }

        #(#lookup_fns)*

        impl MultiBackend {
            #(#into_variant_functions)*

            pub fn lookup_sql_type<ST>(lookup: &mut dyn std::any::Any) -> MultiTypeMetadata
            where #(#lookup_sql_type_bounds,)*
            {
                let mut ret = MultiTypeMetadata::default();
                #(#lookup_impl)*
                ret
            }
        }

        impl MultiBackend {
            pub fn walk_variant_ast<'b, T>(
                ast_node: &'b T,
                pass: diesel::query_builder::AstPass<'_, 'b, Self>,
            ) -> diesel::QueryResult<()>
            where #(#query_fragment_impl_bounds,)*
            {
                use diesel::internal::derives::multiconnection::AstPassHelper;
                match pass.backend() {
                    #(#query_fragment_impl_variants,)*
                }
            }
        }

        pub enum MultiRawValue<'a> {
            #(#value_variants,)*
        }

        impl MultiRawValue<'_> {
            pub fn from_sql<T, ST>(self) -> diesel::deserialize::Result<T>
            where #(#backend_from_sql_bounds,)*
            {
                match self {
                    #(#from_sql_match_arms,)*
                }
            }
        }

        impl diesel::backend::Backend for MultiBackend {
            type QueryBuilder = super::query_builder::MultiQueryBuilder;
            type RawValue<'a> = MultiRawValue<'a>;
            type BindCollector<'a> = super::bind_collector::MultiBindCollector<'a>;
        }

        #[derive(::core::default::Default)]
        #[allow(non_snake_case)]
        pub struct MultiTypeMetadata {
            #(#type_metadata_variants,)*
        }

        impl diesel::sql_types::TypeMetadata for MultiBackend {
            type TypeMetadata = MultiTypeMetadata;

            type MetadataLookup = dyn std::any::Any;
        }

        pub struct MultiReturningClause;
        pub struct MultiInsertWithDefaultKeyword;
        pub struct MultiBatchInsertSupport;
        pub struct MultiBatchUpdateSupport;
        pub struct MultiDefaultValueClauseForInsert;
        pub struct MultiEmptyFromClauseSyntax;
        pub struct MultiExistsSyntax;
        pub struct MultiArrayComparisonSyntax;
        pub struct MultiConcatClauseSyntax;
        pub struct MultiSelectStatementSyntax;
        pub struct MultiUpdateStatementSyntax;
        pub struct MultiInsertStatementSyntax;
        pub struct MultiAliasSyntax;

        pub struct MultiWindowFrameClauseGroupSupport;
        pub struct MultiWindowFrameExclusionSupport;
        pub struct MultiAggregateFunctionExpressions;
        pub struct MultiBuiltInWindowFunctionRequireOrder;

        impl diesel::backend::SqlDialect for MultiBackend {
            type ReturningClause = MultiReturningClause;
            // no on conflict support is also the default
            type OnConflictClause = diesel::internal::derives::multiconnection::sql_dialect::on_conflict_clause::DoesNotSupportOnConflictClause;
            type InsertWithDefaultKeyword = MultiInsertWithDefaultKeyword;
            type BatchInsertSupport = MultiBatchInsertSupport;
            type BatchUpdateSupport = MultiBatchUpdateSupport;
            type DefaultValueClauseForInsert = MultiDefaultValueClauseForInsert;
            type EmptyFromClauseSyntax = MultiEmptyFromClauseSyntax;
            type ExistsSyntax = MultiExistsSyntax;
            type ArrayComparison = MultiArrayComparisonSyntax;
            type ConcatClause = MultiConcatClauseSyntax;
            type SelectStatementSyntax = MultiSelectStatementSyntax;
            type UpdateStatementSyntax = MultiUpdateStatementSyntax;
            type InsertStatementSyntax = MultiInsertStatementSyntax;
            type AliasSyntax = MultiAliasSyntax;
            type WindowFrameClauseGroupSupport = MultiWindowFrameClauseGroupSupport;
            type WindowFrameExclusionSupport = MultiWindowFrameExclusionSupport;
            type AggregateFunctionExpressions = MultiAggregateFunctionExpressions;
            type BuiltInWindowFunctionRequireOrder = MultiBuiltInWindowFunctionRequireOrder;
            type SqlFunctionParameterNotation = diesel::internal::derives::multiconnection::sql_dialect::sql_function_parameter_notation::PositionalNotationOnly;
        }

        impl diesel::internal::derives::multiconnection::TrustedBackend for MultiBackend {}
        impl diesel::internal::derives::multiconnection::DieselReserveSpecialization for MultiBackend {}

        #(#has_sql_type_impls)*
    }
}
