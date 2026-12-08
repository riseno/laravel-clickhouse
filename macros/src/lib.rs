//! The `migrations!` macro, which `laravel-clickhouse` re-exports.

use std::path::{Path, PathBuf};

use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::ext::IdentExt;
use syn::parse::{Parse, ParseStream};
use syn::{Ident, Item, LitStr, Token, Visibility};

/// Defines a function that returns every ClickHouse migration in a directory, as Laravel's
/// `laravel::db::migrations!` does for SQL databases.
///
/// ```ignore
/// laravel_clickhouse::migrations!(fn migrations = "database/clickhouse");
///
/// providers.add(laravel_clickhouse::ClickHouseServiceProvider::default().migrations(migrations()));
/// ```
///
/// The path is relative to the crate's `Cargo.toml`. Each `.rs` file directly inside it is a
/// module with a `pub async fn up(clickhouse: &Connection)`, and optionally a
/// `pub async fn down` that undoes it. Each `.sql` file is a migration in SQL, as
/// `sql_migration!` reads it. Both are compiled into the binary and named after their file.
/// Subdirectories are left out.
///
/// Cargo doesn't notice a new file in the directory on its own, so watch it in `build.rs`:
///
/// ```ignore
/// println!("cargo::rerun-if-changed=database/clickhouse");
/// ```
#[proc_macro]
pub fn migrations(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    let input = syn::parse_macro_input!(input as Input);
    expand(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// `[vis] fn name = "directory"`.
struct Input {
    visibility: Visibility,
    name: Ident,
    directory: LitStr,
}

impl Parse for Input {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let visibility = input.parse()?;
        input.parse::<Token![fn]>()?;
        let name = input.parse()?;
        input.parse::<Token![=]>()?;
        let directory = input.parse()?;

        Ok(Self {
            visibility,
            name,
            directory,
        })
    }
}

fn expand(input: &Input) -> syn::Result<TokenStream> {
    let error = |message: String| syn::Error::new(input.directory.span(), message);
    let manifest = std::env::var("CARGO_MANIFEST_DIR")
        .map_err(|_| error("`CARGO_MANIFEST_DIR` isn't set".into()))?;
    let directory = Path::new(&manifest).join(input.directory.value());
    let directory_path = utf8(&directory).map_err(error)?;

    let mut modules = Vec::new();
    let mut migrations = Vec::new();
    let mut unparsed = false;
    for (index, file) in files(&directory).map_err(error)?.iter().enumerate() {
        let name = &file.name;
        let path = utf8(&file.path).map_err(error)?;
        if file.sql {
            migrations.push(quote! {
                ::laravel_clickhouse::Migration::sql(#name, ::core::include_str!(#path))
            });
            continue;
        }

        let module = format_ident!("__{index}");
        let file_name = format!("{name}.rs");
        modules.push(quote! {
            #[path = #file_name]
            mod #module;
        });
        // Once included, the compiler reports a file that doesn't parse where it is.
        let Some(source) = std::fs::read_to_string(&file.path)
            .ok()
            .and_then(|text| syn::parse_file(&text).ok())
        else {
            unparsed = true;
            continue;
        };

        let up = quote! {
            ::laravel_clickhouse::Migration::new(#name, |clickhouse| async move {
                #module::up(&clickhouse).await
            })
        };
        migrations.push(if has_down(name, &source.items).map_err(error)? {
            quote! {
                #up.down(|clickhouse| async move { #module::down(&clickhouse).await })
            }
        } else {
            up
        });
    }
    if unparsed {
        migrations.clear();
    }

    let Input {
        visibility, name, ..
    } = input;
    let container = format_ident!("__{}_clickhouse_migrations", name.unraw());
    // Mounting the directory on the module lets each file's `#[path]` be its bare name.
    Ok(quote! {
        #[doc(hidden)]
        #[path = #directory_path]
        mod #container {
            #(#modules)*

            pub(super) fn load() -> ::std::vec::Vec<::laravel_clickhouse::Migration> {
                ::std::vec![#(#migrations),*]
            }
        }

        #visibility fn #name() -> ::std::vec::Vec<::laravel_clickhouse::Migration> {
            #container::load()
        }
    })
}

struct MigrationFile {
    name: String,
    path: PathBuf,
    sql: bool,
}

/// The directory's `.rs` and `.sql` files, in name order. Subdirectories and dotfiles are left out.
fn files(directory: &Path) -> Result<Vec<MigrationFile>, String> {
    let unreadable =
        |error: std::io::Error| format!("`{}` can't be read: {error}", directory.display());
    if !directory.is_dir() {
        return Err(format!(
            "there's no migrations directory `{}`",
            directory.display()
        ));
    }

    let mut files = Vec::new();
    for entry in std::fs::read_dir(directory).map_err(unreadable)? {
        let path = entry.map_err(unreadable)?.path();
        let sql = match path.extension().and_then(|extension| extension.to_str()) {
            Some("rs") => false,
            Some("sql") => true,
            _ => continue,
        };
        let name = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .ok_or_else(|| format!("migration `{}` isn't named in UTF-8", path.display()))?;
        if path.is_file() && !name.starts_with('.') {
            files.push(MigrationFile {
                name: name.to_owned(),
                path,
                sql,
            });
        }
    }
    files.sort_by(|a, b| a.name.cmp(&b.name));

    Ok(files)
}

/// Whether the migration has a `down`. Every migration has an `up`.
fn has_down(name: &str, items: &[Item]) -> Result<bool, String> {
    let function = |wanted: &str| {
        items
            .iter()
            .any(|item| matches!(item, Item::Fn(function) if function.sig.ident == wanted))
    };
    if !function("up") {
        return Err(format!(
            "migration `{name}` has no top-level `pub async fn up`"
        ));
    }

    Ok(function("down"))
}

fn utf8(path: &Path) -> Result<&str, String> {
    path.to_str()
        .ok_or_else(|| format!("`{}` isn't valid UTF-8", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(source: &str) -> Vec<Item> {
        syn::parse_file(source).unwrap().items
    }

    #[test]
    fn a_migration_has_an_up_and_maybe_a_down() {
        let up = "pub async fn up(clickhouse: &Connection) -> laravel::Result<()> { Ok(()) }";
        let down = "pub async fn down(clickhouse: &Connection) -> laravel::Result<()> { Ok(()) }";

        assert_eq!(has_down("a", &items(up)), Ok(false));
        assert_eq!(has_down("a", &items(&format!("{up}\n{down}"))), Ok(true));
        assert_eq!(
            has_down("2026_12_08_120000_a", &items(down)),
            Err("migration `2026_12_08_120000_a` has no top-level `pub async fn up`".into())
        );
    }
}
