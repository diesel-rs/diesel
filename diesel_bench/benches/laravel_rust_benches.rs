//! Benchmarks for the ORM of [Laravel for Rust](https://crates.io/crates/laravel-rust)
//! (`laravel::model` / `laravel::db`).
//!
//! The benchmarks use the ORM the way its documentation recommends:
//!
//! * trivial query: `User::all()`, which hydrates `#[model]` structs
//! * medium complex query: model queries can't select columns of a joined table (they always
//!   select all columns of their own table), so this uses the query builder with the models' typed
//!   columns (`User::id.eq(Post::user_id)`, `User::hair_color.eq(..)`), decodes each row into a
//!   tuple and splits it into a user and an optional post, like the sqlx benchmark does
//! * associations: eager loading with `with(User::posts.with(Post::comments))` (three queries)
//! * insert: `User::insert` with `row!`, one statement per batch
//!
//! Every query goes through laravel's own connection pool, which is limited to a single connection,
//! like the other benchmarks use a single connection. Laravel only runs queries inside an
//! application context, so each iteration enters one with `Application::scope`, as each request of
//! a laravel application does.
use super::Bencher;
#[cfg(not(feature = "sqlite"))]
use super::consts;
use laravel::Application;
use laravel::config::database::ConnectionConfig;
use laravel::db;
use laravel::model::{HasMany, Model, Relation, model, row};
use tokio::runtime::Runtime;

#[model]
pub struct User {
    pub id: i32,
    pub name: String,
    pub hair_color: Option<String>,
    #[has_many]
    pub posts: HasMany<Post>,
}

#[model]
pub struct Post {
    pub id: i32,
    pub user_id: i32,
    pub title: String,
    pub body: Option<String>,
    #[has_many]
    pub comments: HasMany<Comment>,
}

#[model]
pub struct Comment {
    pub id: i32,
    pub post_id: i32,
    pub text: String,
}

/// A row of the medium complex query, before it is split into a user and an optional post: the
/// columns of `users`, then the columns of `posts`, which the left join makes nullable.
type UserWithPost = (
    i32,
    String,
    Option<String>,
    Option<i32>,
    Option<i32>,
    Option<String>,
    Option<String>,
);

/// The plain user and post values the medium complex query produces, as in the sqlx benchmark.
#[allow(dead_code)]
pub struct PlainUser {
    pub id: i32,
    pub name: String,
    pub hair_color: Option<String>,
}

#[allow(dead_code)]
pub struct PlainPost {
    pub id: i32,
    pub user_id: i32,
    pub title: String,
    pub body: Option<String>,
}

#[cfg(feature = "postgres")]
fn database() -> (ConnectionConfig, Vec<&'static str>) {
    dotenvy::dotenv().ok();
    let url = dotenvy::var("PG_DATABASE_URL")
        .or_else(|_| dotenvy::var("DATABASE_URL"))
        .expect("DATABASE_URL must be set in order to run tests");
    (
        ConnectionConfig::new(url),
        consts::postgres::CLEANUP_QUERIES.to_vec(),
    )
}

#[cfg(feature = "mysql")]
fn database() -> (ConnectionConfig, Vec<&'static str>) {
    dotenvy::dotenv().ok();
    let url = dotenvy::var("MYSQL_DATABASE_URL")
        .or_else(|_| dotenvy::var("DATABASE_URL"))
        .expect("DATABASE_URL must be set in order to run tests");
    (
        ConnectionConfig::new(url),
        consts::mysql::CLEANUP_QUERIES.to_vec(),
    )
}

#[cfg(feature = "mariadb")]
fn database() -> (ConnectionConfig, Vec<&'static str>) {
    dotenvy::dotenv().ok();
    let url = dotenvy::var("MARIADB_DATABASE_URL")
        .or_else(|_| dotenvy::var("DATABASE_URL"))
        .expect("DATABASE_URL must be set in order to run tests");
    // Laravel generates MariaDB specific SQL only for `mariadb://` URLs.
    let url = match url.strip_prefix("mysql://") {
        Some(rest) => format!("mariadb://{rest}"),
        None => url,
    };
    (
        ConnectionConfig::new(url),
        consts::mariadb::CLEANUP_QUERIES.to_vec(),
    )
}

#[cfg(feature = "sqlite")]
fn database() -> (ConnectionConfig, Vec<&'static str>) {
    let mut config = ConnectionConfig::new("sqlite::memory:");
    // Every physical connection to `:memory:` is a separate, empty database, so the pool must
    // never close or replace its only connection.
    config.idle_timeout = None;
    config.max_lifetime = None;
    let mut setup = super::SQLITE_MIGRATION_SQL.to_vec();
    setup.extend([
        "DELETE FROM comments",
        "DELETE FROM posts",
        "DELETE FROM users",
    ]);
    (config, setup)
}

fn connection() -> (Application, Runtime) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("Failed to start runtime");

    let (mut config, setup) = database();
    config.max_connections = 1;

    let app = Application::configure()
        // In-memory defaults for the parts of the framework the benchmarks don't use (cache,
        // sessions, queues, ...). Nothing in the database layer depends on the environment.
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_config(move |c, _| {
            c.database.default = "bench".into();
            c.database.add_connection("bench", config);
        })
        .create();

    rt.block_on(app.scope(async || {
        let connection = db::default_connection().unwrap();
        for query in &setup {
            connection.query(*query).unprepared().await.unwrap();
        }
    }));

    (app, rt)
}

async fn insert_users(size: usize, hair_color_init: impl Fn(usize) -> Option<&'static str>) {
    let rows = (0..size).map(|idx| {
        row!(User {
            name: format!("User {idx}"),
            hair_color: hair_color_init(idx).map(String::from),
        })
    });
    let inserted = User::insert(rows).await.unwrap();
    assert_eq!(inserted as usize, size);
}

pub fn bench_trivial_query(b: &mut Bencher, size: usize) {
    let (app, rt) = connection();

    rt.block_on(app.scope(async || insert_users(size, |_| None).await));

    b.to_async(&rt).iter(|| {
        app.scope(async || {
            let users = User::all().await.unwrap();
            assert_eq!(users.len(), size);
            users
        })
    });
}

pub fn bench_medium_complex_query(b: &mut Bencher, size: usize) {
    let (app, rt) = connection();

    rt.block_on(app.scope(async || {
        insert_users(size, |i| Some(if i % 2 == 0 { "black" } else { "brown" })).await
    }));
    let expected = size.div_ceil(2);

    b.to_async(&rt).iter(|| {
        app.scope(async || {
            let rows: Vec<UserWithPost> = db::table(User::META.table)
                .left_join(Post::META.table, User::id.eq(Post::user_id))
                .filter(User::hair_color.eq("black"))
                .select((
                    User::id,
                    User::name,
                    User::hair_color,
                    Post::id,
                    Post::user_id,
                    Post::title,
                    Post::body,
                ))
                .get()
                .await
                .unwrap();
            assert_eq!(rows.len(), expected);

            rows.into_iter()
                .map(|(id, name, hair_color, post_id, user_id, title, body)| {
                    let user = PlainUser {
                        id,
                        name,
                        hair_color,
                    };
                    let post = post_id.map(|id| PlainPost {
                        id,
                        user_id: user_id.unwrap(),
                        title: title.unwrap(),
                        body,
                    });
                    (user, post)
                })
                .collect::<Vec<_>>()
        })
    });
}

pub fn bench_insert(b: &mut Bencher, size: usize) {
    let (app, rt) = connection();

    b.to_async(&rt)
        .iter(|| app.scope(async || insert_users(size, |_| Some("hair_color")).await));
}

pub fn loading_associations_sequentially(b: &mut Bencher) {
    #[cfg(feature = "sqlite")]
    const USER_NUMBER: usize = 9;

    #[cfg(not(feature = "sqlite"))]
    const USER_NUMBER: usize = 100;

    // SETUP A TON OF DATA
    let (app, rt) = connection();

    let (user_count, post_count, comment_count) = rt.block_on(app.scope(async || {
        insert_users(USER_NUMBER, |i| {
            Some(if i % 2 == 0 { "black" } else { "brown" })
        })
        .await;

        let all_users = User::all().await.unwrap();
        let posts = all_users.iter().flat_map(|user| {
            let user_id = user.id;
            (0..10).map(move |i| {
                row!(Post {
                    user_id: user_id,
                    title: format!("Post {i} by user {user_id}"),
                    body: None,
                })
            })
        });
        Post::insert(posts).await.unwrap();

        let all_posts = Post::all().await.unwrap();
        let comments = all_posts.iter().flat_map(|post| {
            let post_id = post.id;
            (0..10).map(move |i| {
                row!(Comment {
                    post_id: post_id,
                    text: format!("Comment {i} on post {post_id}"),
                })
            })
        });
        Comment::insert(comments).await.unwrap();
        let comment_count = Comment::query().count().await.unwrap() as usize;

        assert_eq!(all_users.len(), USER_NUMBER);
        assert_eq!(all_posts.len(), USER_NUMBER * 10);
        assert_eq!(comment_count, USER_NUMBER * 10 * 10);
        (all_users.len(), all_posts.len(), comment_count)
    }));

    // ACTUAL BENCHMARK
    b.to_async(&rt).iter(|| {
        app.scope(async || {
            let users = User::query()
                .with(User::posts.with(Post::comments))
                .get()
                .await
                .unwrap();

            // Check that every relation was really loaded.
            assert_eq!(users.len(), user_count);
            let posts = users.iter().map(|u| u.posts.len()).sum::<usize>();
            assert_eq!(posts, post_count);
            let comments = users
                .iter()
                .flat_map(|u| u.posts.iter())
                .map(|p| p.comments.len())
                .sum::<usize>();
            assert_eq!(comments, comment_count);
            users
        })
    });
}
