//! Official Google Android system-image catalog and installation commands.

use crate::cli::AndroidCommand;
use crate::commands::format::format_bytes;
use anyhow::{Context, Result, bail};
use bd_home::Home;
use provision::android::{self as provision_android, AndroidImage, AndroidTag};

pub(crate) fn android(home: &Home, command: AndroidCommand) -> Result<()> {
    home.ensure_layout()
        .context("could not create the project home")?;
    match command {
        AndroidCommand::Catalog {
            tag,
            abi,
            full_license,
            json,
        } => {
            let images = provision_android::catalog(home, tag.map(Into::into), abi.as_deref())?;
            if json {
                println!("{}", serde_json::to_string_pretty(&images)?);
            } else {
                print_android_catalog(&images, full_license);
            }
            Ok(())
        }
        AndroidCommand::Install {
            api,
            tag,
            abi,
            accept_license,
            print_license,
            keep_archive,
            force,
            json,
        } => install_android(
            home,
            &InstallAndroidOptions {
                api: &api,
                tag: tag.into(),
                abi: abi.as_deref(),
                accept_license,
                print_license,
                keep_archive,
                force,
                json,
            },
        ),
        AndroidCommand::Installed { json } => {
            let images = provision_android::list_installed(home)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&images)?);
            } else if images.is_empty() {
                println!("No Android system images installed under the project SDK.");
            } else {
                println!(
                    "{:<8} {:<20} {:<10} {:<8} Backend",
                    "API", "Tag", "ABI", "Revision"
                );
                for image in &images {
                    println!(
                        "{:<8} {:<20} {:<10} {:<8} {}",
                        image.api,
                        image.tag.id(),
                        image.abi,
                        image.revision,
                        image.backend
                    );
                    println!("  {}", image.path.display());
                }
            }
            Ok(())
        }
    }
}

#[allow(clippy::struct_excessive_bools)]
pub(crate) struct InstallAndroidOptions<'a> {
    pub(crate) api: &'a str,
    pub(crate) tag: AndroidTag,
    pub(crate) abi: Option<&'a str>,
    pub(crate) accept_license: bool,
    pub(crate) print_license: bool,
    pub(crate) keep_archive: bool,
    pub(crate) force: bool,
    pub(crate) json: bool,
}

pub(crate) fn install_android(home: &Home, options: &InstallAndroidOptions<'_>) -> Result<()> {
    let images = provision_android::catalog(home, Some(options.tag), options.abi)?;
    let Some(image) = images.iter().find(|image| image.api == options.api) else {
        let mut available: Vec<&str> = images.iter().map(|image| image.api.as_str()).collect();
        available.sort_unstable();
        available.dedup();
        bail!(
            "no {} image for API `{}` on this ABI; available API levels: {}",
            options.tag.display(),
            options.api,
            if available.is_empty() {
                "none".to_owned()
            } else {
                available.join(", ")
            }
        );
    };

    if options.print_license {
        print_android_license(image);
        return Ok(());
    }
    if !options.accept_license {
        print_android_license(image);
        bail!("review the license above and re-run with --accept-license");
    }

    println!(
        "Installing {} for API {} ({})",
        image.display_name, image.api, image.abi
    );
    println!("Archive: {} ({} bytes)", image.url, image.size);
    println!("SHA-1:   {}", image.sha1);
    let installed =
        provision_android::install_image(home, image, options.force, options.keep_archive)?;
    if options.json {
        println!("{}", serde_json::to_string_pretty(&installed)?);
    } else {
        println!("Installed Android system image");
        println!("Path:    {}", installed.path.display());
        println!("API:     {}", installed.api);
        println!("Tag:     {}", installed.tag.id());
        println!("ABI:     {}", installed.abi);
        println!("Backend: {}", installed.backend);
        println!(
            "Note: this is an official Android Emulator system image. Stock QEMU boot is not supported or claimed."
        );
    }
    Ok(())
}

pub(crate) fn print_android_license(image: &AndroidImage) {
    println!("Image:   {}", image.display_name);
    println!("API:     {} ({})", image.api, image.abi);
    println!("License: {}", image.license_id);
    println!();
    println!("{}", image.license_text);
    println!();
}

pub(crate) fn print_android_catalog(images: &[AndroidImage], full_license: bool) {
    if images.is_empty() {
        println!("No official images matched the requested tag and ABI.");
        return;
    }
    println!(
        "{:<7} {:<22} {:<10} {:<9} {:>10}  Backend",
        "API", "Tag", "ABI", "Revision", "Size"
    );
    for image in images {
        println!(
            "{:<7} {:<22} {:<10} {:<9} {:>10}  {}",
            image.api,
            image.tag.id(),
            image.abi,
            image.revision,
            format_bytes(image.size),
            image.backend
        );
    }
    println!();
    println!(
        "Images are downloaded from official Google repositories and verified by size and SHA-1."
    );
    println!("Google Play images are Android Emulator images; stock QEMU boot is not supported.");
    if full_license {
        for image in images {
            println!();
            println!(
                "===== API {} / {} / {} =====",
                image.api,
                image.tag.id(),
                image.abi
            );
            println!("License: {}", image.license_id);
            println!("{}", image.license_text);
        }
    }
}
