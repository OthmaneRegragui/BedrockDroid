//! Project disk-image commands.

use crate::cli::ImageCommand;
use crate::commands::format::format_bytes;
use anyhow::{Context, Result};
use bd_home::Home;
use provision::images::{self as provision_images, LocalImage};

pub(crate) fn image(home: &Home, command: ImageCommand) -> Result<()> {
    match command {
        ImageCommand::Create {
            name,
            size_gib,
            force,
            json,
        } => {
            let image = provision_images::create_blank_image(home, &name, size_gib, force)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&image)?);
            } else {
                println!("Created blank disk image");
                println!("Path: {}", image.path.display());
                println!("Size: {} (sparse raw)", format_bytes(image.size_bytes));
                println!("This disk is blank; it does not contain Android.");
            }
            Ok(())
        }
        ImageCommand::List { json } => {
            home.ensure_layout()
                .context("could not create the project home")?;
            let images = provision_images::list_images(home)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&images)?);
            } else {
                print_images(&images);
            }
            Ok(())
        }
        ImageCommand::Import {
            name,
            source,
            force,
            json,
        } => {
            let image = provision_images::import_image(home, &name, &source, force)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&image)?);
            } else {
                println!("Imported disk image");
                println!("Path:   {}", image.path.display());
                println!("Size:   {}", format_bytes(image.size_bytes));
                println!("Source: {}", image.source.display());
            }
            Ok(())
        }
    }
}

pub(crate) fn print_images(images: &[LocalImage]) {
    if images.is_empty() {
        println!("No images under the project images directory.");
        println!("Create one with `bdctl image create smoke.raw`.");
        return;
    }
    println!("{:<32} {:>12}  Kind", "Name", "Size");
    for image in images {
        println!(
            "{:<32} {:>12}  {}",
            image.name,
            format_bytes(image.size_bytes),
            if image.sparse { "sparse raw" } else { "raw" }
        );
    }
}
