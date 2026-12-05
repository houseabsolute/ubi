use crate::{
    archive::{ArchiveEntry, SevenZipEntriesIterator, TarEntriesIterator, ZipEntriesIterator},
    extension::{Extension, ExtensionError},
    ubi::Download,
};
use anyhow::{anyhow, Context, Result};
use binstall_tar::Archive as TarArchive;
use cap_std::{ambient_authority, fs::Dir};
use itertools::Itertools;
use log::{debug, info};
use std::{
    collections::HashMap,
    ffi::OsString,
    fmt::Debug,
    fs::{self, create_dir_all, File, Permissions},
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Component, Path, PathBuf},
};
use strum::IntoEnumIterator;
use tempfile::{tempdir, NamedTempFile, PersistError, TempDir};
use walkdir::WalkDir;
use xz2::read::XzDecoder;
use zip::ZipArchive;
use zstd::stream::read::Decoder as ZstdDecoder;

#[cfg(target_family = "unix")]
use std::fs::set_permissions;
#[cfg(target_family = "unix")]
use std::os::unix::fs::PermissionsExt;

pub(crate) trait Installer: Debug {
    /// Checks whatever we can know about the install path before downloading anything, so that we
    /// fail before spending time on a download that we already know we cannot install.
    fn check_install_path(&self) -> Result<()>;

    fn install(&self, download: &Download) -> Result<()>;
}

#[derive(Debug)]
pub(crate) struct ExeInstaller {
    install_path: PathBuf,
    install_path_is_from_rename_exe_to: bool,
    exe_file_stem_is_from_exe_flag: bool,
    exe_file_stem: String,
    is_windows: bool,
    extensions: Vec<&'static str>,
}

#[derive(Debug)]
pub(crate) struct ArchiveInstaller {
    install_root: PathBuf,
}

/// The install directory is one we create files under. If there's already a file at that path,
/// creating it fails with a bare OS error - `File exists` when we create the directory, `Not a
/// directory` when we write under it - and neither says which path is the problem or what to do
/// about it. The directory always comes from `--in`, even when `--rename-exe` named the last
/// component of the install path, so that's the only flag worth naming.
fn check_install_dir_is_not_a_file(install_dir: &Path) -> Result<()> {
    if install_dir.is_dir() {
        return Ok(());
    }

    // Both `is_dir` and `exists` follow symlinks, so a symlink to a directory is not in the way.
    // A symlink to nothing looks like an empty path to them, but it is still in the way, and it
    // produces the same bare `File exists` as a regular file does.
    let what = if install_dir.exists() {
        "a file"
    } else if install_dir.symlink_metadata().is_ok() {
        "a symlink that doesn't point to anything"
    } else {
        return Ok(());
    };

    Err(anyhow!(
        "the install directory at {} is {what}, not a directory - remove it or pass a different `--in` value",
        install_dir.display(),
    ))
}

impl ExeInstaller {
    pub(crate) fn new(
        install_path: PathBuf,
        install_path_is_from_rename_exe_to: bool,
        exe_file_stem_is_from_exe_flag: bool,
        exe: String,
        is_windows: bool,
    ) -> Self {
        // The order of this list sets which file we pick when an archive has more than one match.
        // We put `.exe` first because a `.bat`, `.cmd`, or `.vbs` file next to it is usually a
        // launcher for the `.exe`, and the `.exe` is the real program.
        let extensions = if is_windows {
            Extension::iter()
                .filter(super::extension::Extension::is_windows_only)
                .sorted_by_key(|e| *e != Extension::Exe)
                .map(|e| e.extension())
                .collect()
        } else {
            vec![]
        };

        ExeInstaller {
            install_path,
            install_path_is_from_rename_exe_to,
            exe_file_stem_is_from_exe_flag,
            exe_file_stem: exe,
            is_windows,
            extensions,
        }
    }

    fn extract_executable(&self, downloaded_file: &Path) -> Result<PathBuf> {
        match Extension::from_path(downloaded_file)? {
            Some(
                Extension::Tar
                | Extension::TarBz
                | Extension::TarBz2
                | Extension::TarGz
                | Extension::TarXz
                | Extension::TarZst
                | Extension::Tbz
                | Extension::Tgz
                | Extension::Txz
                | Extension::Tzst,
            ) => self.extract_executable_from_tarball(downloaded_file),
            Some(Extension::Bz | Extension::Bz2) => self.unbzip(downloaded_file),
            Some(Extension::Gz) => self.ungzip(downloaded_file),
            Some(Extension::Xz) => self.unxz(downloaded_file),
            Some(Extension::Zst) => self.unzstd(downloaded_file),
            Some(Extension::SevenZip) => self.extract_executable_from_7z(downloaded_file),
            Some(Extension::Zip) => self.extract_executable_from_zip(downloaded_file),
            Some(
                Extension::AppImage
                | Extension::Bat
                | Extension::Bash
                | Extension::Cjs
                | Extension::Cmd
                | Extension::Fish
                | Extension::Js
                | Extension::Ksh
                | Extension::Lua
                | Extension::Mjs
                | Extension::Php
                | Extension::Pl
                | Extension::Ps1
                | Extension::Rb
                | Extension::Tcl
                | Extension::Vbs
                | Extension::Zsh
                | Extension::Exe
                | Extension::Jar
                | Extension::Phar
                | Extension::Py
                | Extension::Pyz
                | Extension::Sh,
            )
            | None => self.copy_executable(downloaded_file),
        }
    }

    fn extract_executable_from_tarball(&self, downloaded_file: &Path) -> Result<PathBuf> {
        debug!(
            "extracting executable from tarball at {}",
            downloaded_file.display(),
        );

        // Iterating through the archive both here and in `best_match_from_archive` is really
        // gross. But this is necessary because the underlying `Entry` structs returned by
        // `arch.entries` are only valid for the duration of the loop iteration. That's because they
        // rely on the position of the underlying file handle. It'd be nice to just be able to seek
        // that handle back to the start of the file, but the readers provided by various decoders,
        // like `BzDecoder`, do not implement the `Seek` trait.
        //
        // So the only viable solution is find the entry, then _re-open_ the file and go through the
        // entries again until we find the one we want.

        let mut arch = tar_reader_for(downloaded_file)?;
        let entries = arch.entries().with_context(|| {
            format!(
                "failed to get entries from tarball at {}",
                downloaded_file.display()
            )
        })?;
        if let Some(idx) =
            self.best_match_from_archive(TarEntriesIterator::new(entries), "tarball")?
        {
            let mut arch2 = tar_reader_for(downloaded_file)?;
            for (i, entry) in arch2
                .entries()
                .with_context(|| {
                    format!(
                        "failed to get entries from tarball at {}",
                        downloaded_file.display()
                    )
                })?
                .enumerate()
            {
                let mut entry = entry.with_context(|| {
                    format!(
                        "failed to read tarball entry at index {i} from {}",
                        downloaded_file.display()
                    )
                })?;
                if i != idx {
                    continue;
                }

                let entry_path = entry
                    .path()
                    .with_context(|| {
                        format!(
                            "failed to get path from tarball entry at index {i} in {}",
                            downloaded_file.display()
                        )
                    })?
                    .into_owned();
                let install_path = self.maybe_munged_install_path(&entry_path)?;
                debug!(
                    "extracting tarball entry named {} to {}",
                    entry_path.display(),
                    install_path.display(),
                );
                self.create_install_dir().with_context(|| {
                    format!(
                        "failed to create installation directory for {}",
                        install_path.display()
                    )
                })?;
                self.check_install_path_is_not_a_dir(&install_path)?;
                replace_file(&install_path, &mut entry).with_context(|| {
                    format!(
                        "failed to extract executable named {} into {}",
                        entry_path.display(),
                        install_path.display()
                    )
                })?;

                return Ok(install_path);
            }
        }

        self.could_not_find_archive_matches_error()
    }

    fn extract_executable_from_7z(&self, downloaded_file: &Path) -> Result<PathBuf> {
        debug!(
            "extracting executable from 7z file at {}",
            downloaded_file.display()
        );

        let best_match = self.best_match_from_archive(
            SevenZipEntriesIterator::new(
                sevenz_rust2::ArchiveReader::new(
                    open_file(downloaded_file)?,
                    sevenz_rust2::Password::empty(),
                )
                .with_context(|| {
                    format!(
                        "failed to create 7z archive reader for {}",
                        downloaded_file.display()
                    )
                })?,
            ),
            "sevenzip",
        )?;

        if let Some(idx) = best_match {
            let mut archive = sevenz_rust2::ArchiveReader::new(
                open_file(downloaded_file)?,
                sevenz_rust2::Password::empty(),
            )
            .with_context(|| {
                format!(
                    "failed to create 7z archive reader for {}",
                    downloaded_file.display()
                )
            })?;

            let entry = archive.archive().files[idx].clone();
            let path = entry.path().with_context(|| {
                format!(
                    "failed to get path from 7z entry at index {idx} in {}",
                    downloaded_file.display()
                )
            })?;
            let install_path = self.maybe_munged_install_path(&path)?;
            debug!(
                "extracting 7z entry named {} to {}",
                path.display(),
                install_path.display(),
            );
            let buffer = archive.read_file(entry.name()).with_context(|| {
                format!(
                    "failed to read 7z entry named {} from {}",
                    entry.name(),
                    downloaded_file.display()
                )
            })?;
            self.create_install_dir().with_context(|| {
                format!(
                    "failed to create installation directory for {}",
                    install_path.display()
                )
            })?;

            self.check_install_path_is_not_a_dir(&install_path)?;
            replace_file(&install_path, &mut buffer.as_slice())?;

            return Ok(install_path);
        }

        self.could_not_find_archive_matches_error()
    }

    fn extract_executable_from_zip(&self, downloaded_file: &Path) -> Result<PathBuf> {
        debug!(
            "extracting executable from zip file at {}",
            downloaded_file.display()
        );

        let mut zip = ZipArchive::new(open_file(downloaded_file)?).with_context(|| {
            format!(
                "failed to create zip archive reader for {}",
                downloaded_file.display()
            )
        })?;
        if let Some(idx) = self.best_match_from_archive(ZipEntriesIterator::new(&mut zip), "zip")? {
            let mut zf = zip.by_index(idx).with_context(|| {
                format!(
                    "failed to get zip entry at index {idx} from {}",
                    downloaded_file.display()
                )
            })?;

            let zf_name = zf.name()?.to_string();
            let zf_path = Path::new(&zf_name);
            let install_path = self.maybe_munged_install_path(zf_path)?;
            debug!(
                "extracting zip file entry named {} to {}",
                zf_name,
                install_path.display(),
            );
            let mut buffer: Vec<u8> =
                Vec::with_capacity(usize::try_from(zf.size()).with_context(|| {
                    format!(
                        "failed to convert zip file size to usize for entry {} in {}",
                        zf_name,
                        downloaded_file.display()
                    )
                })?);
            zf.read_to_end(&mut buffer).with_context(|| {
                format!(
                    "failed to read zip entry {} from {}",
                    zf_name,
                    downloaded_file.display()
                )
            })?;
            self.create_install_dir().with_context(|| {
                format!(
                    "failed to create installation directory for {}",
                    install_path.display()
                )
            })?;

            self.check_install_path_is_not_a_dir(&install_path)?;
            replace_file(&install_path, &mut buffer.as_slice())?;

            return Ok(install_path);
        }

        self.could_not_find_archive_matches_error()
    }

    fn best_match_from_archive<'a>(
        &self,
        archive: impl Iterator<Item = Result<Box<dyn ArchiveEntry + 'a>>>,
        archive_type: &'static str,
    ) -> Result<Option<usize>> {
        let mut exact_matches: Vec<(usize, usize)> = vec![];
        let mut possible_matches: Vec<(usize, usize)> = vec![];

        for (i, entry) in archive.enumerate() {
            let entry = entry
                .with_context(|| format!("failed to read {archive_type} entry at index {i}"))?;
            if !entry.is_file() {
                continue;
            }

            let path = entry.path().with_context(|| {
                format!("failed to get path from {archive_type} entry at index {i}")
            })?;

            debug!("found {archive_type} entry with path `{}`", path.display());
            if let Some(file_name) = path.file_name() {
                if let Some(file_name) = file_name.to_str() {
                    if self.archive_member_is_exact_match(file_name) {
                        debug!("found {archive_type} file entry with exact match: `{file_name}`");
                        exact_matches.push((self.extension_rank(file_name), i));
                    } else if self.archive_member_is_partial_match(file_name) {
                        // On Windows, we assume that the file is executable if it matches the
                        // expected name, because Windows doesn't have executable bits.
                        let rank = if self.is_windows {
                            Some(self.extension_rank(file_name))
                        } else {
                            let is_executable = entry.is_executable().with_context(|| {
                                format!(
                                    "failed to check if {archive_type} entry at index {i} is executable"
                                )
                            })?;
                            Self::unix_partial_match_rank(file_name, is_executable)
                        };
                        if let Some(rank) = rank {
                            debug!(
                                "found {archive_type} file entry with partial match: `{file_name}`"
                            );
                            possible_matches.push((rank, i));
                        }
                    }
                }
            }
        }

        // `min_by_key` returns the first of several equal items, so with no extension preference
        // we keep the archive order.
        //
        // On Windows the extension counts for more than an exact name. A `.bat`, `.cmd` or `.vbs`
        // file is often a launcher for the `.exe`, so `project-x86_64.exe` should beat
        // `project.cmd`. We put the exact matches first, so an exact name only wins a tie between
        // files with the same extension. Elsewhere an exact name has no extension to compare, so
        // it beats any partial match.
        if self.is_windows {
            return Ok(exact_matches
                .into_iter()
                .chain(possible_matches)
                .min_by_key(|(rank, _)| *rank)
                .map(|(_, i)| i));
        }
        Ok(exact_matches
            .into_iter()
            .min_by_key(|(rank, _)| *rank)
            .or_else(|| possible_matches.into_iter().min_by_key(|(rank, _)| *rank))
            .map(|(_, i)| i))
    }

    // Zip and 7z files don't reliably record whether a member is executable, so we have to guess
    // from the name. Docs, man pages, configs and shell completions often start with the project
    // name too, like `project.md`, `project.1`, `project.toml` or `project.bash`, and they can come
    // before the program in the archive. A name with no extension, or one that's only a version or
    // platform, is most likely the program, so it wins. An extension we keep on install, like
    // `.bash`, might be a script we should install, so we keep it as a fallback. Anything else,
    // like `.md` or a compressed `.1.gz`, is most likely not a program, so we skip it. A lower rank
    // is a better match, and `None` means skip.
    fn unix_partial_match_rank(file_name: &str, is_executable: Option<bool>) -> Option<usize> {
        match is_executable {
            Some(true) => Some(0),
            Some(false) => None,
            None => match Extension::from_path(Path::new(file_name)) {
                Ok(None) => Some(0),
                Ok(Some(ext)) if ext.should_preserve_extension_on_install() => Some(1),
                _ => {
                    debug!("skipping `{file_name}`, since its extension says it's not a program");
                    None
                }
            },
        }
    }

    // A lower rank is a better match. See `new` for why the extensions are in the order they are.
    fn extension_rank(&self, file_name: &str) -> usize {
        let file_name = file_name.to_lowercase();
        self.extensions
            .iter()
            .position(|ext| file_name.ends_with(ext))
            // With no extensions to prefer, every match ranks the same, so we keep archive order.
            .unwrap_or(0)
    }

    fn archive_member_is_exact_match(&self, file_name: &str) -> bool {
        if self.extensions.is_empty() {
            return file_name == self.exe_file_stem;
        }

        // We only have extensions on Windows, where file names are not case sensitive.
        let file_name = file_name.to_lowercase();
        self.extensions
            .iter()
            .map(|&ext| format!("{}{}", self.exe_file_stem.to_lowercase(), ext))
            .any(|n| n == file_name)
    }

    fn archive_member_is_partial_match(&self, file_name: &str) -> bool {
        if self.extensions.is_empty() {
            return file_name.starts_with(&self.exe_file_stem);
        }

        // We only have extensions on Windows, where file names are not case sensitive.
        let file_name = file_name.to_lowercase();
        file_name.starts_with(&self.exe_file_stem.to_lowercase())
            && self.extensions.iter().any(|&ext| file_name.ends_with(ext))
    }

    fn could_not_find_archive_matches_error(&self) -> Result<PathBuf> {
        let expect_names = if self.extensions.is_empty() {
            format!("{}*", self.exe_file_stem)
        } else {
            self.extensions
                .iter()
                .map(|ext| format!("{}*{}", self.exe_file_stem, ext))
                .collect::<Vec<_>>()
                .join(" ")
        };

        debug!("could not find any entries matching [{expect_names}]");
        Err(anyhow!(
            "could not find any files matching [{expect_names}] in the downloaded archive file",
        ))
    }

    fn unbzip(&self, downloaded_file: &Path) -> Result<PathBuf> {
        debug!("uncompressing executable from bzip file");
        self.write_to_install_path(bzip2_reader(open_file(downloaded_file)?))
    }

    fn ungzip(&self, downloaded_file: &Path) -> Result<PathBuf> {
        debug!("uncompressing executable from gzip file");
        self.write_to_install_path(gzip_reader(open_file(downloaded_file)?))
    }

    fn unxz(&self, downloaded_file: &Path) -> Result<PathBuf> {
        debug!("uncompressing executable from xz file");
        let reader = XzDecoder::new_multi_decoder(open_file(downloaded_file)?);
        self.write_to_install_path(reader)
    }

    fn unzstd(&self, downloaded_file: &Path) -> Result<PathBuf> {
        debug!("uncompressing executable from zstd file");
        let reader = ZstdDecoder::new(open_file(downloaded_file)?)?;
        self.write_to_install_path(reader)
    }

    fn write_to_install_path(&self, mut reader: impl Read) -> Result<PathBuf> {
        self.create_install_dir().with_context(|| {
            format!(
                "failed to create installation directory for {}",
                self.install_path.display()
            )
        })?;
        let install_path = if self.install_path_is_from_rename_exe_to {
            self.install_path.clone()
        } else {
            self.maybe_add_windows_exe_extension(self.install_path.clone())
        };
        self.check_install_path_is_not_a_dir(&install_path)?;
        replace_file(&install_path, &mut reader)?;
        Ok(install_path)
    }

    fn copy_executable(&self, exe_file: &Path) -> Result<PathBuf> {
        debug!("copying executable to final location");
        self.create_install_dir().with_context(|| {
            format!(
                "failed to create installation directory for {}",
                self.install_path.display()
            )
        })?;

        let install_path = self.maybe_munged_install_path(exe_file)?;
        self.check_install_path_is_not_a_dir(&install_path)?;
        replace_file(&install_path, &mut open_file(exe_file)?)?;

        Ok(install_path)
    }

    fn create_install_dir(&self) -> Result<()> {
        let Some(path) = self.install_path.parent() else {
            return Err(anyhow!(
                "install path at {} has no parent",
                self.install_path.display()
            ));
        };

        check_install_dir_is_not_a_file(path)?;

        debug!("creating directory at {}", path.display());
        create_dir_all(path)
            .with_context(|| format!("could not create a directory at {}", path.display()))
    }

    /// Installing to a path that already exists as a directory fails deep inside the standard
    /// library, where the only thing we can report is a bare `Is a directory (os error 21)`.
    /// Checking for this case lets us tell the user what actually went wrong and what to do about
    /// it. We name only the flag that produced the path, so we don't suggest changing one that has
    /// nothing to do with the conflict.
    fn check_install_path_is_not_a_dir(&self, install_path: &Path) -> Result<()> {
        if !install_path.is_dir() {
            return Ok(());
        }

        // The install path is the `--in` directory plus a last component, so `--in` is always
        // worth changing. The last component comes from `--rename-exe` if that was passed, and
        // otherwise from `--exe` if that was passed. When it comes from neither, it's the project
        // name, and there's no flag to change.
        let flags = if self.install_path_is_from_rename_exe_to {
            "`--in` or `--rename-exe`"
        } else if self.exe_file_stem_is_from_exe_flag {
            "`--in` or `--exe`"
        } else {
            "`--in`"
        };
        Err(anyhow!(
            "cannot install to {} because there is already a directory at that path - remove it or pass a different {flags} value",
            install_path.display(),
        ))
    }

    fn maybe_munged_install_path<P: AsRef<Path>>(&self, path: P) -> Result<PathBuf> {
        let install_path = self.install_path.clone();

        // If the user specifies an explicit path with `--rename-exe`, then we want to use that
        // exactly as given.
        if self.install_path_is_from_rename_exe_to {
            debug!("install path was explicitly set, not munging the install path");
            return Ok(install_path);
        }

        // We only look at the extension to see if it's one we keep on the installed file. One we
        // don't know isn't one we keep, so we install the file without it instead of failing.
        let ext = match Extension::from_path(path.as_ref()) {
            Ok(ext) => ext,
            Err(e) if e.downcast_ref::<ExtensionError>().is_some() => {
                debug!("{e}, so we will not keep it on install");
                None
            }
            Err(e) => return Err(e),
        };
        if let Some(ext) = ext {
            if ext.should_preserve_extension_on_install() {
                debug!("preserving the {} extension on install", ext.extension());
                return Ok(add_extension(install_path, ext.extension_without_dot()));
            }
        }

        Ok(self.maybe_add_windows_exe_extension(install_path))
    }

    // Windows only runs a file as a program if it has an extension like `.exe`. When the file we
    // install has no extension of its own to keep, like a gzipped binary, we add `.exe` so the
    // installed file can be run. If the install name already ends in an extension that Windows
    // runs, like `--exe tool.cmd`, we trust the user and keep it.
    fn maybe_add_windows_exe_extension(&self, install_path: PathBuf) -> PathBuf {
        if !self.is_windows {
            return install_path;
        }
        if matches!(
            file_name_extension(&install_path),
            Ok(Some(ext)) if ext.is_windows_only()
        ) {
            return install_path;
        }

        debug!("adding the .exe extension to the install path for Windows");
        add_extension(install_path, "exe")
    }

    #[cfg(target_family = "windows")]
    fn chmod_executable(_exe: &Path) -> Result<()> {
        Ok(())
    }

    #[cfg(target_family = "unix")]
    fn chmod_executable(exe: &Path) -> Result<()> {
        match set_permissions(exe, Permissions::from_mode(0o755)) {
            Ok(()) => Ok(()),
            Err(e) => Err(anyhow::Error::new(e)),
        }
    }
}

// We write to a temp file in the same directory and then rename it over the install path. Writing
// into the old file fails on Linux when the old executable is running, and it writes through a
// symlink at the install path to whatever the link points to. A failed write also leaves the old
// file in place. The temp file must be in the same directory so the rename stays on one filesystem.
fn replace_file(install_path: &Path, reader: &mut impl Read) -> Result<()> {
    let Some(mut temp) = temp_file_next_to(install_path)? else {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(install_path)
            .with_context(|| {
                format!(
                    "could not create a file in the directory for {}, and failed to open it for \
                     writing",
                    install_path.display()
                )
            })?;
        return write_content(reader, &mut file, install_path);
    };
    write_content(reader, temp.as_file_mut(), install_path)?;
    move_temp_file_into_place(temp, install_path, None)
}

// This replaces the file at `to` the same way. On Unix, like `fs::copy`, it gives the new file the
// permissions of the file at `from`. On Windows, `NamedTempFile::persist` clears the read-only
// attribute, which is fine, since a read-only file would stop the next install from replacing it.
fn copy_file_into_place(from: &Path, to: &Path) -> Result<()> {
    let Some(mut temp) = temp_file_next_to(to)? else {
        fs::copy(from, to)?;
        return Ok(());
    };
    let mut source = open_file(from)?;
    let permissions = source
        .metadata()
        .with_context(|| format!("failed to read the metadata for {}", from.display()))?
        .permissions();
    write_content(&mut source, temp.as_file_mut(), to)?;
    move_temp_file_into_place(temp, to, Some(permissions))
}

// Creating the temp file needs write access to the directory. Writing into the old file only needs
// write access to that file, so a user who owns a file in a directory they can't write to, like
// `/usr/local/bin`, could upgrade it before we started replacing files. So when we can't create the
// temp file but there is a regular file at `path`, we return `None` and the caller writes into that
// file instead. We don't do this for a symlink, since we'd write to whatever it points to.
fn temp_file_next_to(path: &Path) -> Result<Option<NamedTempFile>> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    match NamedTempFile::new_in(dir) {
        Ok(temp) => Ok(Some(temp)),
        Err(e)
            if e.kind() == io::ErrorKind::PermissionDenied
                && fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) =>
        {
            debug!(
                "cannot create a temp file in {} ({e}), so we will write into {}",
                dir.display(),
                path.display(),
            );
            Ok(None)
        }
        Err(e) => {
            Err(e).with_context(|| format!("failed to create a temp file in {}", dir.display()))
        }
    }
}

// We write to a `File` so that a copy from another file can use the fast path that `io::copy` has
// for copying from one file to another.
fn write_content(reader: &mut impl Read, file: &mut File, path: &Path) -> Result<()> {
    std::io::copy(reader, file)
        .with_context(|| format!("failed to write content for {}", path.display()))?;
    Ok(())
}

// When `permissions` is set, the file at `path` ends up with them. Otherwise the caller sets the
// permissions it wants afterwards.
fn move_temp_file_into_place(
    temp: NamedTempFile,
    path: &Path,
    permissions: Option<Permissions>,
) -> Result<()> {
    if let Some(permissions) = &permissions {
        temp.as_file()
            .set_permissions(permissions.clone())
            .with_context(|| format!("failed to set the permissions for {}", path.display()))?;
    }

    let Err(PersistError { error, file: temp }) = temp.persist(path) else {
        return Ok(());
    };
    if !can_write_into_old_file_after(&error, path) {
        return Err(error).with_context(|| {
            format!(
                "failed to move the new file into place at {}",
                path.display()
            )
        });
    }

    debug!(
        "cannot move the new file into place at {} ({error}), so we will write into it",
        path.display(),
    );
    write_temp_file_into(temp, path, permissions).with_context(|| {
        format!(
            "failed to move the new file into place at {} ({error}), and failed to write into it",
            path.display()
        )
    })
}

// The rename can fail even when we could create the temp file. A file that is bind-mounted into a
// container on its own is a mount point, and renaming over one fails with `EBUSY`. Writing into
// the old file is the only way to install there, and it worked before we started replacing files,
// so we fall back to that. We don't do it for any other error, since writing into the old file
// can leave it broken if the write fails, and for other errors we'd rather leave the old file
// alone. As in `temp_file_next_to`, we don't do this for a symlink, since we'd write to whatever
// it points to.
fn can_write_into_old_file_after(rename_error: &io::Error, path: &Path) -> bool {
    cfg!(target_family = "unix")
        && rename_error.kind() == io::ErrorKind::ResourceBusy
        && fs::symlink_metadata(path).is_ok_and(|m| m.is_file())
}

fn write_temp_file_into(
    mut temp: NamedTempFile,
    path: &Path,
    permissions: Option<Permissions>,
) -> Result<()> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(path)?;
    temp.as_file_mut().seek(SeekFrom::Start(0))?;
    write_content(temp.as_file_mut(), &mut file, path)?;
    if let Some(permissions) = permissions {
        file.set_permissions(permissions)?;
    }
    Ok(())
}

// We append the extension instead of using `set_extension`, because `set_extension` replaces
// everything after the last dot, so a name like `lua5.4` would become `lua5.exe`. If the name
// already ends with the extension, ignoring case, we leave it alone so we don't make
// `tool.exe.exe`.
//
// But if the name ends in a different extension that we keep on installed files, as with
// `--exe project.exe`, we replace it. A name like `project.exe.bat` would not run when you type
// `project` on Windows, and the old extension doesn't describe the file anyway.
fn add_extension(path: PathBuf, ext: &str) -> PathBuf {
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(ext))
    {
        return path;
    }

    let path = if matches!(
        file_name_extension(&path),
        Ok(Some(e)) if e.should_preserve_extension_on_install()
    ) {
        path.with_extension("")
    } else {
        path
    };

    let mut name = path.into_os_string();
    name.push(".");
    name.push(ext);
    PathBuf::from(name)
}

// We only look at the file name, since the directories above it don't matter here.
// `Extension::from_path` can also panic on a path that isn't valid UTF-8, which a directory name
// might not be.
fn file_name_extension(path: &Path) -> Result<Option<Extension>> {
    match path.file_name() {
        Some(name) => Extension::from_path(Path::new(name)),
        None => Ok(None),
    }
}

impl Installer for ExeInstaller {
    fn check_install_path(&self) -> Result<()> {
        // The install directory is fixed no matter what the downloaded file turns out to be, so a
        // file in the way there can always be reported before we download anything.
        if let Some(parent) = self.install_path.parent() {
            check_install_dir_is_not_a_file(parent)?;
        }

        // We only know the final install path up front when the user named it exactly. Otherwise
        // the downloaded file may have an extension that we preserve, which we cannot know until
        // we have seen the file, and the install path grows that extension. On Windows we may also
        // add `.exe`. Checking the path
        // without the extension here would reject an install that was going to write to the path
        // with the extension and succeed. Those cases are caught by the check at each install site
        // instead, just not as early.
        if !self.install_path_is_from_rename_exe_to {
            return Ok(());
        }

        self.check_install_path_is_not_a_dir(&self.install_path)
    }

    fn install(&self, download: &Download) -> Result<()> {
        let real_exe = self.extract_executable(&download.archive_path)?;
        Self::chmod_executable(&real_exe).with_context(|| {
            format!(
                "failed to set executable permissions on {}",
                real_exe.display()
            )
        })?;
        info!("Installed executable into {}", real_exe.display());

        Ok(())
    }
}

impl ArchiveInstaller {
    pub(crate) fn new(install_path: PathBuf) -> Self {
        ArchiveInstaller {
            install_root: install_path,
        }
    }

    fn extract_entire_archive(&self, downloaded_file: &Path) -> Result<()> {
        let td = tempdir().with_context(|| {
            format!(
                "failed to create temporary directory for extracting {}",
                downloaded_file.display()
            )
        })?;

        match Extension::from_path(downloaded_file)? {
            Some(
                Extension::Tar
                | Extension::TarBz
                | Extension::TarBz2
                | Extension::TarGz
                | Extension::TarXz
                | Extension::TarZst
                | Extension::Tbz
                | Extension::Tgz
                | Extension::Txz
                | Extension::Tzst,
            ) => Self::extract_entire_tarball(downloaded_file, td.path()).with_context(|| {
                format!("failed to extract tarball at {}", downloaded_file.display())
            })?,
            Some(Extension::SevenZip) => {
                Self::extract_entire_7z(downloaded_file, td.path()).with_context(|| {
                    format!(
                        "failed to extract 7z archive at {}",
                        downloaded_file.display()
                    )
                })?;
            }
            Some(Extension::Zip) => Self::extract_entire_zip(downloaded_file, td.path())
                .with_context(|| {
                    format!(
                        "failed to extract zip archive at {}",
                        downloaded_file.display()
                    )
                })?,
            _ => {
                return Err(anyhow!(
                    concat!(
                        "the downloaded release asset, {}, does not appear to be an",
                        " archive file so we cannot extract all of its contents",
                    ),
                    downloaded_file.display(),
                ))
            }
        }

        self.copy_extracted_contents(&td)?;

        Ok(())
    }

    fn extract_entire_tarball(downloaded_file: &Path, into: &Path) -> Result<()> {
        debug!(
            "extracting entire tarball at {} to {}",
            downloaded_file.display(),
            into.display()
        );

        let mut arch = tar_reader_for(downloaded_file)?;
        arch.unpack(into)
            .with_context(|| format!("failed to unpack tarball to {}", into.display()))?;

        Ok(())
    }

    fn extract_entire_7z(downloaded_file: &Path, into: &Path) -> Result<()> {
        debug!(
            "extracting entire 7z file at {} to {}",
            downloaded_file.display(),
            into.display()
        );

        // `decompress_file` ignores the Unix modes stored in the archive, so executables would lose
        // their executable bit. We use the library's own extraction and then apply the mode.
        sevenz_rust2::decompress_with_extract_fn(
            open_file(downloaded_file)?,
            into,
            |entry, reader, dest| {
                let extracted = sevenz_rust2::default_entry_extract_fn(entry, reader, dest)?;
                #[cfg(target_family = "unix")]
                if let Some(mode) = unix_mode_from_7z_entry(entry) {
                    set_permissions(dest, Permissions::from_mode(mode))?;
                }
                Ok(extracted)
            },
        )
        .with_context(|| format!("failed to decompress 7z file to {}", into.display()))?;
        Ok(())
    }

    fn extract_entire_zip(downloaded_file: &Path, into: &Path) -> Result<()> {
        debug!(
            "extracting entire zip file at {} to {}",
            downloaded_file.display(),
            into.display(),
        );

        let mut zip = ZipArchive::new(open_file(downloaded_file)?).with_context(|| {
            format!(
                "failed to create zip archive reader for {}",
                downloaded_file.display()
            )
        })?;
        zip.extract(into).with_context(|| {
            format!(
                "failed to extract zip archive from {} to {}",
                downloaded_file.display(),
                into.display()
            )
        })?;
        Ok(())
    }

    fn copy_extracted_contents(&self, td: &TempDir) -> Result<()> {
        let copy_from = match Self::extracted_contents_top_level_dir(td.path())? {
            Some(dir) => dir,
            None => td.path().to_path_buf(),
        };
        check_extracted_symlinks(&copy_from)?;
        check_for_dirs_in_the_way(&copy_from, &self.install_root)?;

        debug!(
            "copying extracted contents from {} to {}",
            copy_from.display(),
            self.install_root.display(),
        );

        create_dir_all(&self.install_root).with_context(|| {
            format!(
                "failed to create directory at {}",
                self.install_root.display()
            )
        })?;
        let root = Dir::open_ambient_dir(&self.install_root, ambient_authority())
            .with_context(|| format!("failed to open {}", self.install_root.display()))?;

        let mut installed_symlinks: Vec<(PathBuf, PathBuf)> = vec![];
        let res = self.copy_entries(&copy_from, &root, &mut installed_symlinks);

        // A link that didn't resolve when we installed it passed the check in `copy_entries`. The
        // entries we installed after it may have made it resolve, and with an existing link in the
        // install root, it can now lead outside the root. So we check every link once more at the
        // end. We do this even when the copy failed, and we don't stop at the first bad link, so
        // that we remove every link that leads outside the root.
        #[cfg(target_family = "unix")]
        let res = installed_symlinks
            .iter()
            .fold(res, |res, (rel_path, target_path)| {
                res.and(check_installed_symlink(&root, rel_path, target_path))
            });

        res
    }

    fn copy_entries(
        &self,
        copy_from: &Path,
        root: &Dir,
        installed_symlinks: &mut Vec<(PathBuf, PathBuf)>,
    ) -> Result<()> {
        // Sorting means that the same archive is always installed in the same order, whatever the
        // filesystem. Without it, which links resolve when we install them would be up to chance.
        for entry in WalkDir::new(copy_from).sort_by_file_name() {
            let entry = entry.with_context(|| {
                format!(
                    "failed to read the extracted contents in {}",
                    copy_from.display()
                )
            })?;
            let full_path = entry.path();
            let rel_path = full_path.strip_prefix(copy_from).with_context(|| {
                format!(
                    "failed to strip prefix {} from path {}",
                    copy_from.display(),
                    full_path.display()
                )
            })?;
            let target_path = self.install_root.join(rel_path);

            // We look at the entry's own type, not the type of what a symlink points to. Following
            // links would turn a link to a directory into an empty directory, a link to a file into
            // a copy, and a dangling link into an error.
            let file_type = entry.file_type();
            check_for_symlinks_in_install_path(
                root,
                &self.install_root,
                rel_path,
                !file_type.is_dir(),
            )?;
            if file_type.is_symlink() {
                copy_symlink(full_path, &target_path)?;
                // We checked the archive's links where they were extracted, but an existing link in
                // the install root that we wrote through can put this one somewhere else, like a
                // shallower dir. From there its target may lead outside the root, so we check it
                // again where it ended up.
                #[cfg(target_family = "unix")]
                check_installed_symlink(root, rel_path, &target_path)?;
                installed_symlinks.push((rel_path.to_path_buf(), target_path));
            } else if file_type.is_dir() {
                debug!("creating directory {}", target_path.display());
                create_dir_all(&target_path).with_context(|| {
                    format!("failed to create directory at {}", target_path.display())
                })?;
            } else {
                debug!(
                    "copying file {} to {}",
                    full_path.display(),
                    target_path.display(),
                );
                // The entry may have been a link in an earlier install. On Unix, renaming the new
                // file over the link replaces the link and not what it points to, but we remove
                // the link first so we don't depend on how each platform handles that.
                if fs::symlink_metadata(&target_path).is_ok_and(|m| m.file_type().is_symlink()) {
                    debug!("removing the old symlink at {}", target_path.display());
                    fs::remove_file(&target_path).with_context(|| {
                        format!(
                            "failed to remove the old symlink at {}",
                            target_path.display()
                        )
                    })?;
                }
                remove_empty_dir_in_the_way(&target_path)?;
                copy_file_into_place(full_path, &target_path).with_context(|| {
                    format!(
                        "failed to copy file from {} to {}",
                        full_path.display(),
                        target_path.display()
                    )
                })?;
            }
        }

        Ok(())
    }

    // We check whether everything in the archive is under one top-level dir because some projects
    // use a top-level dir like `project-x86-64-Linux`, which is pretty annoying to work with. In
    // this case, it's a lot friendlier to install this into `~/bin/project`, so the directory tree
    // ends up with the same structure on all platforms.
    fn extracted_contents_top_level_dir(contents_dir: &Path) -> Result<Option<PathBuf>> {
        let mut prefixes: HashMap<PathBuf, OsString> = HashMap::new();
        debug!(
            "checking whether extracted contents at {} share a single top-level dir",
            contents_dir.display(),
        );
        for entry in fs::read_dir(contents_dir).with_context(|| {
            format!(
                "could not read {} after unpacking the archive into it",
                contents_dir.display(),
            )
        })? {
            let full_path = entry
                .with_context(|| {
                    format!(
                        "could not read directory entry in {}",
                        contents_dir.display()
                    )
                })?
                .path();

            debug!("found entry in temp dir: {}", full_path.display());

            // If the entry is a file in the top-level of the install dir, then there's no common
            // directory prefix.
            if full_path.is_file()
                && full_path
                    .parent()
                    .expect("path of entry in temp dir somehow has no parent")
                    == contents_dir
            {
                return Ok(None);
            }

            let Ok(path) = full_path.strip_prefix(contents_dir) else {
                return Err(anyhow!(
                    "temp dir {} contains a path {} that somehow isn't in itself",
                    contents_dir.display(),
                    full_path.display(),
                ));
            };

            if let Some(prefix) = path.components().next() {
                prefixes.insert(full_path.clone(), prefix.as_os_str().to_os_string());
            } else {
                return Err(anyhow!("directory entry has no path components"));
            }
        }

        if prefixes.len() == 1 {
            let (path, prefix) = prefixes.into_iter().next().unwrap();
            debug!(
                "the extracted archive has a single common prefix: `{}`",
                prefix.to_string_lossy(),
            );
            return Ok(Some(path));
        }

        debug!("the extracted archive has multiple top-level files or directories");

        Ok(None)
    }
}

// 7-Zip marks an entry that stores a Unix mode by setting this bit in its Windows attributes. The
// mode itself goes in the high 16 bits.
#[cfg(target_family = "unix")]
const SEVEN_ZIP_UNIX_EXTENSION: u32 = 0x8000;

#[cfg(target_family = "unix")]
const S_IFMT: u32 = 0o170_000;
#[cfg(target_family = "unix")]
const S_IFREG: u32 = 0o100_000;

// We only apply modes to regular files. Directory entries come before their children, so a
// read-only directory mode would make writing the children fail. The library writes symlink
// entries as plain files, and their stored 0o777 mode would make those files world-writable. We
// also drop the setuid, setgid, and sticky bits, since this is an untrusted download, and we skip a
// mode of 0, which would leave a file the user can't read.
#[cfg(target_family = "unix")]
fn unix_mode_from_7z_entry(entry: &sevenz_rust2::ArchiveEntry) -> Option<u32> {
    if !entry.has_windows_attributes || entry.windows_attributes & SEVEN_ZIP_UNIX_EXTENSION == 0 {
        return None;
    }
    let st_mode = entry.windows_attributes >> 16;
    if st_mode & S_IFMT != S_IFREG {
        return None;
    }
    let mode = st_mode & 0o777;
    if mode == 0 {
        return None;
    }
    Some(mode)
}

// A symlink that is already in the install root, maybe from an earlier install, could point
// anywhere. Creating a directory or copying a file through it could write outside the install
// root, so we refuse to do that unless the link resolves to somewhere inside the root. We resolve
// it with cap-std, as we do for the archive's own links, since a plain path check can be fooled by
// links that point at other links. The last part of the path is allowed to be any symlink when we
// are about to replace it with a new file or symlink, since we remove the old one first and never
// write through it.
fn check_for_symlinks_in_install_path(
    root: &Dir,
    install_root: &Path,
    rel_path: &Path,
    replacing_last_part: bool,
) -> Result<()> {
    let parts = rel_path.components().collect::<Vec<_>>();
    let mut path = install_root.to_path_buf();
    let mut rel = PathBuf::new();
    for (i, part) in parts.iter().enumerate() {
        path.push(part);
        rel.push(part);
        if replacing_last_part && i == parts.len() - 1 {
            break;
        }
        if !fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
            continue;
        }
        match root.metadata(&rel) {
            Ok(_) => debug!(
                "{} is a symlink that points inside the install directory",
                path.display()
            ),
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied && e.raw_os_error().is_none() => {
                return Err(anyhow!(
                    "cannot install into {} because {} is a symlink that leads outside the install directory, so writing through it is not safe (a link with an absolute path counts as leading outside)",
                    install_root.display(),
                    path.display(),
                ));
            }
            Err(e) => {
                return Err(anyhow::Error::new(e).context(format!(
                    "cannot install into {} because {} is a symlink that ubi could not resolve",
                    install_root.display(),
                    path.display(),
                )));
            }
        }
    }
    Ok(())
}

#[cfg(target_family = "unix")]
fn check_installed_symlink(root: &Dir, rel_path: &Path, installed_at: &Path) -> Result<()> {
    match root.metadata(rel_path) {
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied && e.raw_os_error().is_none() => {
            fs::remove_file(installed_at).with_context(|| {
                format!(
                    "failed to remove the symlink at {}, which leads outside the install directory",
                    installed_at.display()
                )
            })?;
            Err(anyhow!(
                "the symlink at {} in the archive leads outside the install directory once it's installed at {}, because of an existing symlink in the install directory",
                rel_path.display(),
                installed_at.display(),
            ))
        }
        // A link that doesn't resolve yet is fine for now. `check_extracted_symlinks` already
        // checked that it can't lead outside the archive, and we check it again once everything
        // is installed.
        _ => Ok(()),
    }
}

// We check every link in the archive before we copy anything, so that a bad link doesn't leave a
// partial install behind. We resolve the links with cap-std, which resolves a path the way the OS
// does but fails if any step leaves the dir it was opened on. That matters because we strip the
// archive's top-level dir when we install. A link like `../../project/x` leaves the top-level dir
// and comes back in by its name, so it stays inside the archive. But once installed, it points
// outside the install dir. Plain path checks on the resolved link can't catch that.
fn check_extracted_symlinks(copy_from: &Path) -> Result<()> {
    if fs::symlink_metadata(copy_from).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(anyhow!(
            "the top-level directory in the archive, {}, is a symlink, which ubi will not install",
            file_name_for_error(copy_from),
        ));
    }

    let root = Dir::open_ambient_dir(copy_from, ambient_authority())
        .with_context(|| format!("failed to open the directory {}", copy_from.display()))?;
    for entry in WalkDir::new(copy_from) {
        let entry = entry.with_context(|| {
            format!(
                "failed to read the extracted contents in {}",
                copy_from.display()
            )
        })?;
        if !entry.file_type().is_symlink() {
            continue;
        }

        let link = entry.path();
        let rel_link = link.strip_prefix(copy_from).with_context(|| {
            format!(
                "failed to strip prefix {} from path {}",
                copy_from.display(),
                link.display()
            )
        })?;
        let target = fs::read_link(link)
            .with_context(|| format!("failed to read the symlink at {}", link.display()))?;
        match root.metadata(rel_link) {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                check_broken_symlink(&root, rel_link, &target)?;
            }
            Err(e) => return Err(symlink_error(e, rel_link, &target)),
        }
    }

    Ok(())
}

// cap-std can't resolve a broken link, so we resolve the target one part at a time until we reach a
// part that doesn't exist. After that part we only allow plain names, which can only go deeper. A
// `..` there would undo the missing part, and the missing part might exist in the install dir,
// maybe as a link, so we couldn't tell where the rest of the path goes.
fn check_broken_symlink(root: &Dir, rel_link: &Path, target: &Path) -> Result<()> {
    let mut path = rel_link.parent().unwrap_or(Path::new("")).to_path_buf();
    let mut parts = target.components();
    while let Some(part) = parts.next() {
        path.push(part);
        match root.metadata(&path) {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if parts.all(|p| matches!(p, Component::Normal(_))) {
                    return Ok(());
                }
                return Err(anyhow!(
                    "the symlink at {} in the archive points to {}, which uses `..` after a part that doesn't exist or is a broken link, so ubi can't tell where it points",
                    rel_link.display(),
                    target.display(),
                ));
            }
            Err(e) => return Err(symlink_error(e, rel_link, target)),
        }
    }

    // Every part of the target exists, so the link should have resolved. Something must have
    // changed the temp dir while we were checking it.
    Err(anyhow!(
        "failed to resolve the symlink at {}, which points to {}",
        rel_link.display(),
        target.display(),
    ))
}

// cap-std reports a path that leaves the dir as a permission error with no OS error code. A real
// permission error from the OS has a code, and we don't want to call that an escape.
fn symlink_error(e: io::Error, rel_link: &Path, target: &Path) -> anyhow::Error {
    let message = if e.kind() == io::ErrorKind::PermissionDenied && e.raw_os_error().is_none() {
        format!(
            "the symlink at {} in the archive points outside the install directory, to {}",
            rel_link.display(),
            target.display(),
        )
    } else {
        format!("failed to resolve the symlink at {}", rel_link.display())
    };
    anyhow::Error::new(e).context(message)
}

fn file_name_for_error(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

// A file or link can only replace a directory from an earlier install if the directory is empty,
// because we won't delete a tree that may hold the user's own files. Older versions of ubi
// installed a link to a directory as an empty directory, so that case is fine. But a directory in
// one release may be a link or a file in the next. We check every entry before copying anything,
// so that this error doesn't leave a half-done install.
fn check_for_dirs_in_the_way(copy_from: &Path, install_root: &Path) -> Result<()> {
    // We look in the install root with cap-std so that we don't follow an existing link out of
    // it, which could have us tell the user to remove a directory somewhere else. cap-std returns
    // an error for a path that leads out of the root, so we skip that entry, and the copy reports
    // the link before it writes anything there.
    let root = match Dir::open_ambient_dir(install_root, ambient_authority()) {
        Ok(root) => root,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => {
            return Err(
                anyhow::Error::new(e).context(format!("failed to open {}", install_root.display()))
            );
        }
    };

    for entry in WalkDir::new(copy_from).min_depth(1) {
        let entry = entry.with_context(|| {
            format!(
                "failed to read the extracted contents in {}",
                copy_from.display()
            )
        })?;
        let file_type = entry.file_type();
        if file_type.is_dir() {
            continue;
        }
        // On Windows a link to a directory is installed as a directory, so one already there is
        // fine.
        #[cfg(target_family = "windows")]
        if file_type.is_symlink() && entry.path().is_dir() {
            continue;
        }

        let rel_path = entry.path().strip_prefix(copy_from).with_context(|| {
            format!(
                "failed to strip prefix {} from path {}",
                copy_from.display(),
                entry.path().display()
            )
        })?;
        if !root.symlink_metadata(rel_path).is_ok_and(|m| m.is_dir()) {
            continue;
        }
        let is_empty = root
            .read_dir(rel_path)
            .map(|mut entries| entries.next().is_none())
            .with_context(|| {
                format!(
                    "failed to read the directory at {}",
                    install_root.join(rel_path).display()
                )
            })?;
        if !is_empty {
            return Err(anyhow!(
                "cannot install into {} because {} is a directory that is not empty, but the archive has a {} there; remove the directory and run ubi again",
                install_root.display(),
                install_root.join(rel_path).display(),
                if file_type.is_symlink() {
                    "symlink"
                } else {
                    "file"
                },
            ));
        }
    }

    Ok(())
}

#[cfg(target_family = "unix")]
fn copy_symlink(from: &Path, to: &Path) -> Result<()> {
    let target = fs::read_link(from)
        .with_context(|| format!("failed to read the symlink at {}", from.display()))?;
    debug!(
        "creating symlink {} pointing to {}",
        to.display(),
        target.display()
    );
    // Creating a symlink fails if something is already at the path, so we remove an old file, link
    // or empty directory left from an earlier install.
    remove_empty_dir_in_the_way(to)?;
    if fs::symlink_metadata(to).is_ok() {
        fs::remove_file(to)
            .with_context(|| format!("failed to remove the old file at {}", to.display()))?;
    }
    std::os::unix::fs::symlink(&target, to).with_context(|| {
        format!(
            "failed to create a symlink at {} pointing to {}",
            to.display(),
            target.display()
        )
    })
}

// Creating symlinks on Windows needs special rights, so we copy the file the link points to. For a
// link to a directory we only create an empty directory. The walk in `copy_extracted_contents`
// does not follow links, so nothing is copied into it.
#[cfg(target_family = "windows")]
fn copy_symlink(from: &Path, to: &Path) -> Result<()> {
    if from.is_dir() {
        return create_dir_all(to)
            .with_context(|| format!("failed to create directory at {}", to.display()));
    }
    remove_empty_dir_in_the_way(to)?;
    copy_file_into_place(from, to).with_context(|| {
        format!(
            "failed to copy file from {} to {}",
            from.display(),
            to.display()
        )
    })
}

// Older versions of ubi installed a link to a directory as an empty directory, so a reinstall
// finds one where the archive now has a link or a file. `check_for_dirs_in_the_way` has already
// made sure that any directory in the way is empty. `fs::remove_dir` also fails on a directory
// that is not empty, so this can never delete files.
fn remove_empty_dir_in_the_way(path: &Path) -> Result<()> {
    if fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) {
        debug!("removing the empty directory at {}", path.display());
        fs::remove_dir(path)
            .with_context(|| format!("failed to remove the directory at {}", path.display()))?;
    }
    Ok(())
}

impl Installer for ArchiveInstaller {
    /// The install root is a directory we create files under, so a file sitting there is in the
    /// way. Note that this only checks the root itself. A file in the way further down the tree
    /// still fails the old way.
    fn check_install_path(&self) -> Result<()> {
        check_install_dir_is_not_a_file(&self.install_root)
    }

    fn install(&self, download: &Download) -> Result<()> {
        self.extract_entire_archive(&download.archive_path)?;
        info!(
            "Installed contents of archive file into {}",
            self.install_root.display()
        );

        Ok(())
    }
}

fn tar_reader_for(downloaded_file: &Path) -> Result<TarArchive<Box<dyn Read>>> {
    let file = open_file(downloaded_file)?;

    // Tools like `pbzip2` and `pigz` write a file as several compressed streams, so we use readers
    // that read all of them. The xz multi decoder and the zstd decoder already do this.
    //
    // We use `Extension` here, like the picker does, so that a name like `tool.TAR.GZ` that the
    // picker accepted can be unpacked too.
    match Extension::from_path(downloaded_file)? {
        Some(Extension::Tar) | None => Ok(TarArchive::new(Box::new(file))),
        Some(Extension::TarBz | Extension::TarBz2 | Extension::Tbz) => {
            Ok(TarArchive::new(Box::new(bzip2_reader(file))))
        }
        Some(Extension::TarGz | Extension::Tgz) => Ok(TarArchive::new(Box::new(gzip_reader(file)))),
        Some(Extension::TarXz | Extension::Txz) => Ok(TarArchive::new(Box::new(
            XzDecoder::new_multi_decoder(file),
        ))),
        Some(Extension::TarZst | Extension::Tzst) => {
            Ok(TarArchive::new(Box::new(ZstdDecoder::new(file)?)))
        }
        Some(ext) => Err(anyhow!(
            "don't know how to uncompress a tarball with extension = {}",
            ext.extension(),
        )),
    }
}

fn gzip_reader(
    file: File,
) -> MultiStreamReader<flate2::bufread::GzDecoder<PeekReader<BufReader<File>>>> {
    MultiStreamReader::new(BufReader::new(file))
}

fn bzip2_reader(
    file: File,
) -> MultiStreamReader<bzip2::bufread::BzDecoder<PeekReader<BufReader<File>>>> {
    MultiStreamReader::new(BufReader::new(file))
}

// Tools like `pigz` and `pbzip2` write a file as several compressed streams, one after the other,
// so we read all of them. But a file can also end with something that isn't a stream, like zero
// bytes of padding. `gunzip` and `bunzip2` ignore that, and so did the single-stream decoders we
// used before. The multi-stream decoders in `flate2` and `bzip2` try to read it as another stream
// and fail. So we decode one stream at a time, and after each one we only go on if what follows
// starts with the format's magic number.
struct MultiStreamReader<D> {
    decoder: Option<D>,
}

trait StreamDecoder: Read {
    type Inner: BufRead;
    // The bytes that every stream starts with.
    const MAGIC: &'static [u8];

    fn new(reader: PeekReader<Self::Inner>) -> Self;
    fn get_mut(&mut self) -> &mut PeekReader<Self::Inner>;
    fn into_inner(self) -> PeekReader<Self::Inner>;
}

impl<R: BufRead> StreamDecoder for flate2::bufread::GzDecoder<PeekReader<R>> {
    type Inner = R;
    const MAGIC: &'static [u8] = &[0x1f, 0x8b];

    fn new(reader: PeekReader<R>) -> Self {
        Self::new(reader)
    }

    fn get_mut(&mut self) -> &mut PeekReader<R> {
        self.get_mut()
    }

    fn into_inner(self) -> PeekReader<R> {
        self.into_inner()
    }
}

impl<R: BufRead> StreamDecoder for bzip2::bufread::BzDecoder<PeekReader<R>> {
    type Inner = R;
    const MAGIC: &'static [u8] = b"BZh";

    fn new(reader: PeekReader<R>) -> Self {
        Self::new(reader)
    }

    fn get_mut(&mut self) -> &mut PeekReader<R> {
        self.get_mut()
    }

    fn into_inner(self) -> PeekReader<R> {
        self.into_inner()
    }
}

impl<D: StreamDecoder> MultiStreamReader<D> {
    fn new(reader: D::Inner) -> Self {
        Self {
            decoder: Some(D::new(PeekReader::new(reader))),
        }
    }
}

impl<D: StreamDecoder> Read for MultiStreamReader<D> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        // An empty read returns 0, which would look like the end of a stream.
        if buf.is_empty() {
            return Ok(0);
        }

        loop {
            let Some(decoder) = self.decoder.as_mut() else {
                return Ok(0);
            };
            let n = decoder.read(buf)?;
            if n > 0 {
                return Ok(n);
            }

            // The stream ended, so see if another one follows it. We peek through the decoder so
            // that if this fails, a retry still gets every byte, in order.
            let next = decoder.get_mut().peek(D::MAGIC.len())?;
            if next != D::MAGIC {
                if !next.is_empty() {
                    debug!("ignoring the data after the last compressed stream");
                }
                self.decoder = None;
                return Ok(0);
            }
            self.decoder = self.decoder.take().map(|d| D::new(d.into_inner()));
        }
    }
}

// A `BufRead` only shows us what it has in its buffer, and that can be less than a whole magic
// number, for example when the next stream starts on the last byte of the buffer. To see more we
// have to take bytes out of the reader, so we keep those here and hand them out again before
// anything else.
struct PeekReader<R> {
    inner: R,
    // The bytes that `peek` took out of `inner`. The ones before `peeked_pos` were read again
    // already.
    peeked: Vec<u8>,
    peeked_pos: usize,
}

impl<R: BufRead> PeekReader<R> {
    fn new(inner: R) -> Self {
        Self {
            inner,
            peeked: vec![],
            peeked_pos: 0,
        }
    }

    // Returns the next `want` bytes without reading past them. There are fewer only when the data
    // ends first.
    fn peek(&mut self, want: usize) -> io::Result<&[u8]> {
        self.peeked.drain(..self.peeked_pos);
        self.peeked_pos = 0;

        if self.peeked.is_empty() && self.inner.fill_buf()?.len() >= want {
            return Ok(&self.inner.fill_buf()?[..want]);
        }

        while self.peeked.len() < want {
            let buf = self.inner.fill_buf()?;
            if buf.is_empty() {
                break;
            }
            let take = buf.len().min(want - self.peeked.len());
            self.peeked.extend_from_slice(&buf[..take]);
            self.inner.consume(take);
        }

        Ok(&self.peeked[..self.peeked.len().min(want)])
    }
}

impl<R: BufRead> Read for PeekReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let available = self.fill_buf()?;
        let len = available.len().min(buf.len());
        buf[..len].copy_from_slice(&available[..len]);
        self.consume(len);
        Ok(len)
    }
}

impl<R: BufRead> BufRead for PeekReader<R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.peeked_pos < self.peeked.len() {
            return Ok(&self.peeked[self.peeked_pos..]);
        }
        self.inner.fill_buf()
    }

    fn consume(&mut self, amount: usize) {
        if self.peeked_pos < self.peeked.len() {
            self.peeked_pos += amount;
        } else {
            self.inner.consume(amount);
        }
    }
}

fn open_file(path: &Path) -> Result<File> {
    File::open(path).with_context(|| format!("Failed to open file at {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;
    use std::io::Write;
    #[cfg(target_family = "unix")]
    use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
    use tempfile::tempdir;

    #[test]
    fn exe_installer_rejects_a_dir_at_the_install_path() -> Result<()> {
        let td = tempdir()?;

        let installer = |path: &Path, from_rename_exe_to, from_exe| {
            ExeInstaller::new(
                path.to_path_buf(),
                from_rename_exe_to,
                from_exe,
                "some-exe".to_string(),
                false,
            )
        };

        let file = td.path().join("some-exe");
        File::create(&file)?;
        assert!(installer(&file, false, false)
            .check_install_path_is_not_a_dir(&file)
            .is_ok());

        let missing = td.path().join("does-not-exist");
        assert!(installer(&missing, false, false)
            .check_install_path_is_not_a_dir(&missing)
            .is_ok());

        // The error names every flag that produced the path, and only those.
        let dir = td.path().join("in-the-way");
        create_dir_all(&dir)?;
        for (from_rename_exe_to, from_exe, expect, not_expect) in [
            (false, false, vec!["--in"], vec!["--rename-exe", "--exe"]),
            (false, true, vec!["--in", "--exe"], vec!["--rename-exe"]),
            (true, false, vec!["--in", "--rename-exe"], vec!["--exe"]),
            // `--exe` can be passed alongside `--rename-exe`, but then it only says what to look
            // for in the archive. The installed name comes from `--rename-exe`.
            (true, true, vec!["--in", "--rename-exe"], vec!["--exe"]),
        ] {
            let err = installer(&dir, from_rename_exe_to, from_exe)
                .check_install_path_is_not_a_dir(&dir)
                .unwrap_err()
                .to_string();
            assert!(
                err.contains("there is already a directory at that path"),
                "got error: {err}",
            );
            for flag in expect {
                assert!(err.contains(&format!("`{flag}`")), "got error: {err}");
            }
            for flag in not_expect {
                assert!(!err.contains(&format!("`{flag}`")), "got error: {err}");
            }
        }

        Ok(())
    }

    // The install path grows an extension for assets like `.AppImage`, so a directory sitting at
    // the path without that extension is not actually in the way. We can only know that after
    // seeing the downloaded file, so the check before the download has to stay quiet here.
    #[test]
    fn exe_installer_does_not_reject_a_dir_that_the_install_extension_avoids() -> Result<()> {
        let td = tempdir()?;

        let dir = td.path().join("some-exe");
        create_dir_all(&dir)?;

        let installer = ExeInstaller::new(dir.clone(), false, false, "some-exe".to_string(), false);
        assert_ne!(
            installer.maybe_munged_install_path("some-exe.AppImage")?,
            dir,
            "the install path grows the AppImage extension",
        );
        assert!(installer.check_install_path().is_ok());

        // When the user named the install path exactly, we never munge it, so the directory really
        // is in the way and we can say so before downloading anything.
        let installer = ExeInstaller::new(dir.clone(), true, false, "some-exe".to_string(), false);
        assert_eq!(
            installer.maybe_munged_install_path("some-exe.AppImage")?,
            dir
        );
        assert!(installer.check_install_path().is_err());

        Ok(())
    }

    #[test]
    fn exe_installer_rejects_a_file_at_the_install_dir() -> Result<()> {
        let td = tempdir()?;

        let installer = |dir: &Path, from_rename_exe_to| {
            ExeInstaller::new(
                dir.join("some-exe"),
                from_rename_exe_to,
                false,
                "some-exe".to_string(),
                false,
            )
        };

        let dir = td.path().join("some-dir");
        create_dir_all(&dir)?;
        assert!(installer(&dir, false).check_install_path().is_ok());

        // The install directory is created later if it doesn't exist yet.
        let missing = td.path().join("does-not-exist");
        assert!(installer(&missing, false).check_install_path().is_ok());

        // This is checked before we download anything, whether or not the last component of the
        // install path was munged, because the directory itself is never munged.
        let file = td.path().join("in-the-way");
        File::create(&file)?;
        for from_rename_exe_to in [false, true] {
            let err = installer(&file, from_rename_exe_to)
                .check_install_path()
                .unwrap_err()
                .to_string();
            assert!(
                err.contains("is a file, not a directory"),
                "got error: {err}",
            );
            assert!(err.contains("`--in`"), "got error: {err}");
            assert!(!err.contains("`--rename-exe`"), "got error: {err}");
        }

        // The check also guards the point where we create the directory, which is what library
        // users reach when they don't go through `Ubi::install_binary`.
        let err = installer(&file, false)
            .create_install_dir()
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("is a file, not a directory"),
            "got error: {err}",
        );

        Ok(())
    }

    // `is_dir` and `exists` both follow symlinks, so the check has to look past them in both
    // directions: a symlink to a directory is a perfectly good install directory, and a symlink to
    // nothing looks like an empty path to those two while still being in the way.
    #[test]
    #[cfg(target_family = "unix")]
    fn exe_installer_looks_through_a_symlink_at_the_install_dir() -> Result<()> {
        let td = tempdir()?;

        let installer = |dir: &Path| {
            ExeInstaller::new(
                dir.join("some-exe"),
                false,
                false,
                "some-exe".to_string(),
                false,
            )
        };

        let dir = td.path().join("real-dir");
        create_dir_all(&dir)?;
        let to_dir = td.path().join("to-dir");
        symlink(&dir, &to_dir)?;
        assert!(installer(&to_dir).check_install_path().is_ok());

        let dangling = td.path().join("dangling");
        symlink(td.path().join("does-not-exist"), &dangling)?;
        let err = installer(&dangling)
            .check_install_path()
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("is a symlink that doesn't point to anything"),
            "got error: {err}",
        );

        Ok(())
    }

    #[test]
    fn archive_installer_rejects_a_file_at_the_install_root() -> Result<()> {
        let td = tempdir()?;

        let installer = |path: &Path| ArchiveInstaller::new(path.to_path_buf());

        let dir = td.path().join("some-dir");
        create_dir_all(&dir)?;
        assert!(installer(&dir).check_install_path().is_ok());

        // The install root is created later if it doesn't exist yet.
        let missing = td.path().join("does-not-exist");
        assert!(installer(&missing).check_install_path().is_ok());

        let file = td.path().join("in-the-way");
        File::create(&file)?;
        let err = installer(&file)
            .check_install_path()
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("is a file, not a directory"),
            "got error: {err}",
        );

        Ok(())
    }

    #[rstest]
    #[case("test-data/project.7z", None)]
    #[case("test-data/project.AppImage", Some("AppImage"))]
    #[case("test-data/project.bat", Some("bat"))]
    #[case("test-data/project.bz", None)]
    #[case("test-data/project.bz2", None)]
    #[case("test-data/project.exe", Some("exe"))]
    #[case("test-data/project.gz", None)]
    #[case("test-data/project.jar", Some("jar"))]
    #[case("test-data/project.phar", Some("phar"))]
    #[case("test-data/project.py", Some("py"))]
    #[case("test-data/project.pyz", Some("pyz"))]
    #[case("test-data/project.sh", Some("sh"))]
    #[case("test-data/project.tar", None)]
    #[case("test-data/project.tar.bz", None)]
    #[case("test-data/project.tar.bz2", None)]
    #[case("test-data/project.tar.gz", None)]
    #[case("test-data/project.tar.xz", None)]
    #[case("test-data/project.tar.zst", None)]
    #[case("test-data/project.xz", None)]
    #[case("test-data/project.zip", None)]
    #[case("test-data/project.zst", None)]
    #[case("test-data/project", None)]
    // This tests a bug where zip files with partial matches before an exact match would pick the wrong file.
    #[case("test-data/project-with-partial-before-exact.zip", None)]
    // These are archive files that just contain a partial match for the expected executable.
    #[case("test-data/project-with-partial-match.tar.gz", None)]
    #[case("test-data/project-with-partial-match.zip", None)]
    fn exe_installer(
        #[case] archive_path: &str,
        #[case] installed_extension: Option<&str>,
    ) -> Result<()> {
        crate::test_log::init_logging();

        let td = tempdir()?;
        let path_without_subdir = td.path().to_path_buf();
        test_exe_installer(
            archive_path,
            installed_extension,
            path_without_subdir,
            false,
        )?;

        let td = tempdir()?;
        let mut path_with_subdir = td.path().to_path_buf();
        path_with_subdir.push("subdir");
        test_exe_installer(archive_path, installed_extension, path_with_subdir, false)
    }

    // These tests check that we look for project.bat and project.exe in archive files when running
    // on Windows.
    #[rstest]
    #[case("test-data/windows-project-exe.7z", "exe")]
    #[case("test-data/windows-project-bat.tar.gz", "bat")]
    #[case("test-data/windows-project-exe.tar.gz", "exe")]
    #[case("test-data/windows-project-bat.zip", "bat")]
    #[case("test-data/windows-project-exe.zip", "exe")]
    // And these check that we match project-with-stuff.exe.
    #[case("test-data/windows-project-exe-with-partial-match.tar.gz", "exe")]
    #[case("test-data/windows-project-exe-with-partial-match.zip", "exe")]
    // A single compressed file or a bare file has no extension of its own to keep, but Windows
    // still needs `.exe` to run it.
    #[case("test-data/project.bz", "exe")]
    #[case("test-data/project.bz2", "exe")]
    #[case("test-data/project.gz", "exe")]
    #[case("test-data/project.xz", "exe")]
    #[case("test-data/project.zst", "exe")]
    #[case("test-data/project", "exe")]
    fn exe_installer_on_windows(#[case] archive_path: &str, #[case] extension: &str) -> Result<()> {
        crate::test_log::init_logging();

        let td = tempdir()?;
        let install_dir = td.path().to_path_buf();

        test_exe_installer(archive_path, Some(extension), install_dir, true)
    }

    #[rstest]
    #[case::adds_exe("project", true, "project.exe")]
    #[case::keeps_exe("project.exe", true, "project.exe")]
    #[case::keeps_upper_case_exe("PROJECT.EXE", true, "PROJECT.EXE")]
    #[case::keeps_bat("project.bat", true, "project.bat")]
    #[case::keeps_cmd("project.cmd", true, "project.cmd")]
    #[case::keeps_upper_case_vbs("project.VBS", true, "project.VBS")]
    #[case::replaces_ps1("project.ps1", true, "project.exe")]
    #[case::keeps_dotted_name("tool.v2", true, "tool.v2.exe")]
    #[case::not_on_windows("project", false, "project")]
    fn maybe_add_windows_exe_extension(
        #[case] name: &str,
        #[case] is_windows: bool,
        #[case] expect: &str,
    ) {
        let installer = ExeInstaller::new(
            PathBuf::from(name),
            false,
            false,
            "project".to_string(),
            is_windows,
        );
        assert_eq!(
            installer.maybe_add_windows_exe_extension(PathBuf::from(name)),
            PathBuf::from(expect),
        );
    }

    // Windows file names are not case sensitive, so matching an archive member to the `--exe` name
    // should ignore case everywhere.
    #[rstest]
    #[case::exact_match_beats_earlier_partial_match(
        &["Foo-cli.exe", "Foo.exe"],
        "Foo",
        "Foo.exe",
        "Foo.exe"
    )]
    #[case::upper_case_extension(&["tool.EXE"], "tool", "tool.EXE", "tool.exe")]
    #[case::partial_match_ignores_case(&["foo-cli.exe"], "Foo", "foo-cli.exe", "Foo.exe")]
    fn exe_installer_on_windows_ignores_case(
        #[case] members: &[&str],
        #[case] exe: &str,
        #[case] expect_member: &str,
        #[case] expect_installed: &str,
    ) -> Result<()> {
        crate::test_log::init_logging();

        let td = tempdir()?;
        let archive_path = td.path().join("archive.zip");
        let mut zip = zip::ZipWriter::new(File::create(&archive_path)?);
        for name in members {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())?;
            zip.write_all(name.as_bytes())?;
        }
        zip.finish()?;

        let install_dir = td.path().join("bin");
        let installer =
            ExeInstaller::new(install_dir.join(exe), false, true, exe.to_string(), true);
        installer.install(&Download {
            _temp_dir: tempdir()?,
            archive_path,
        })?;

        assert_eq!(
            fs::read_to_string(install_dir.join(expect_installed))?,
            expect_member,
        );

        Ok(())
    }

    // Every format should replace the old file instead of writing into it. Writing into it fails
    // on Linux when the old executable is running, and it writes through a symlink at the install
    // path.
    #[cfg(target_family = "unix")]
    #[rstest]
    #[case("test-data/project.7z")]
    #[case("test-data/project.bz2")]
    #[case("test-data/project.gz")]
    #[case("test-data/project.tar.gz")]
    #[case("test-data/project.xz")]
    #[case("test-data/project.zip")]
    #[case("test-data/project.zst")]
    #[case("test-data/project")]
    fn exe_installer_replaces_a_symlink_at_the_install_path(
        #[case] archive_path: &str,
    ) -> Result<()> {
        crate::test_log::init_logging();

        let td = tempdir()?;
        let target = td.path().join("target");
        fs::write(&target, "original")?;
        let install_path = td.path().join("project");
        symlink(&target, &install_path)?;

        let installer = ExeInstaller::new(
            install_path.clone(),
            false,
            false,
            "project".to_string(),
            false,
        );
        installer.install(&Download {
            _temp_dir: tempdir()?,
            archive_path: PathBuf::from(archive_path),
        })?;

        assert_eq!(fs::read_to_string(&target)?, "original");
        let meta = install_path.symlink_metadata()?;
        assert!(!meta.file_type().is_symlink());
        assert_eq!(meta.permissions().mode() & 0o777, 0o755);

        Ok(())
    }

    // Every format should fall back to writing into the old file when we can't write to its
    // directory. See `temp_file_next_to`. Root can always write to the directory, so as root this
    // only checks that the file is replaced.
    #[cfg(target_family = "unix")]
    #[rstest]
    #[case("test-data/project.7z")]
    #[case("test-data/project.bz2")]
    #[case("test-data/project.gz")]
    #[case("test-data/project.tar.gz")]
    #[case("test-data/project.xz")]
    #[case("test-data/project.zip")]
    #[case("test-data/project.zst")]
    #[case("test-data/project")]
    fn exe_installer_writes_into_the_file_when_the_dir_is_read_only(
        #[case] archive_path: &str,
    ) -> Result<()> {
        crate::test_log::init_logging();

        let td = tempdir()?;
        let dir = td.path().join("bin");
        create_dir_all(&dir)?;
        let install_path = dir.join("project");
        fs::write(&install_path, "old")?;
        fs::set_permissions(&dir, Permissions::from_mode(0o555))?;

        let installer = ExeInstaller::new(
            install_path.clone(),
            false,
            false,
            "project".to_string(),
            false,
        );
        let res = installer.install(&Download {
            _temp_dir: tempdir()?,
            archive_path: PathBuf::from(archive_path),
        });
        fs::set_permissions(&dir, Permissions::from_mode(0o755))?;
        res?;

        assert_ne!(fs::read_to_string(&install_path)?, "old");
        assert_eq!(install_path.metadata()?.permissions().mode() & 0o777, 0o755);
        assert_eq!(
            fs::read_dir(&dir)?.count(),
            1,
            "no temp file is left behind"
        );

        Ok(())
    }

    fn test_exe_installer(
        archive_path: &str,
        installed_extension: Option<&str>,
        install_dir: PathBuf,
        is_windows: bool,
    ) -> Result<()> {
        let mut install_path = install_dir.clone();
        install_path.push("project");

        run_one_exe_installer_test(
            &install_path,
            archive_path,
            installed_extension,
            is_windows,
            false,
        )?;

        let mut install_path = install_dir;
        install_path.push("project.foo");

        run_one_exe_installer_test(
            &install_path,
            archive_path,
            installed_extension,
            is_windows,
            true,
        )?;

        Ok(())
    }

    fn run_one_exe_installer_test(
        install_path: &Path,
        archive_path: &str,
        installed_extension: Option<&str>,
        is_windows: bool,
        install_path_is_from_rename_exe_to: bool,
    ) -> Result<()> {
        let exe_file_stem = "project";

        let installer = ExeInstaller::new(
            install_path.to_path_buf(),
            install_path_is_from_rename_exe_to,
            false,
            exe_file_stem.to_string(),
            is_windows,
        );

        installer.install(&Download {
            // It doesn't matter what we use here. We're not actually going to
            // put anything in this temp dir.
            _temp_dir: tempdir()?,
            archive_path: PathBuf::from(archive_path),
        })?;

        let mut expect_install_path = install_path.to_path_buf();
        if !install_path_is_from_rename_exe_to {
            if let Some(installed_extension) = installed_extension {
                let path = PathBuf::from(format!("foo.{installed_extension}"));
                let ext = Extension::from_path(&path).unwrap().unwrap();
                if ext.should_preserve_extension_on_install() {
                    expect_install_path =
                        add_extension(expect_install_path, ext.extension_without_dot());
                }
            }
        }

        assert!(
            fs::exists(&expect_install_path)?,
            "{} file exists",
            expect_install_path.display()
        );
        // Testing the installed file's length is a shortcut to make sure we install the file we
        // expected to install.
        let expect_len = if Path::new(archive_path)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("pyz"))
        {
            fs::metadata(archive_path)?.len()
        } else {
            3
        };
        let meta = expect_install_path.metadata()?;
        assert_eq!(meta.len(), expect_len);
        #[cfg(target_family = "unix")]
        assert!(meta.permissions().mode() & 0o111 != 0);

        Ok(())
    }

    #[rstest]
    #[case("test-data/project.7z")]
    #[case("test-data/project.tar")]
    #[case("test-data/project.tar.bz")]
    #[case("test-data/project.tar.bz2")]
    #[case("test-data/project.tar.gz")]
    #[case("test-data/project.tar.xz")]
    #[case("test-data/project.tar.zst")]
    #[case("test-data/project.zip")]
    fn archive_installer(#[case] archive_path: &str) -> Result<()> {
        crate::test_log::init_logging();

        let td = tempdir()?;
        let mut path_without_subdir = td.path().to_path_buf();
        path_without_subdir.push("project");
        let mut path_with_subdir = td.path().to_path_buf();
        path_with_subdir.extend(&["subdir", "project"]);

        for install_root in [path_without_subdir, path_with_subdir] {
            let installer = ArchiveInstaller::new(install_root.clone());
            installer.install(&Download {
                // It doesn't matter what we use here. We're not actually going to
                // put anything in this temp dir.
                _temp_dir: tempdir()?,
                archive_path: PathBuf::from(archive_path),
            })?;

            assert!(install_root.exists());
            assert!(install_root.is_dir());

            let bin_dir = install_root.join("bin");
            assert!(bin_dir.exists());
            assert!(bin_dir.is_dir());

            let exe = bin_dir.join("project");
            assert!(exe.exists());
            assert!(exe.is_file());
        }

        Ok(())
    }

    // This archive was made with the `7z` CLI from a directory where `bin/project` has mode 755.
    #[cfg(target_family = "unix")]
    #[test]
    fn archive_installer_keeps_file_modes_from_7z() -> Result<()> {
        crate::test_log::init_logging();

        let td = tempdir()?;
        let install_root = td.path().join("project");
        let installer = ArchiveInstaller::new(install_root.clone());
        installer.install(&Download {
            _temp_dir: tempdir()?,
            archive_path: PathBuf::from("test-data/project-exec.7z"),
        })?;

        let mode = install_root
            .join("bin")
            .join("project")
            .metadata()?
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o755);

        Ok(())
    }

    // The 7z CLI on Unix stores the file's `st_mode` in the high 16 bits of the Windows attributes
    // and sets a flag bit to say it did.
    #[cfg(target_family = "unix")]
    #[rstest]
    #[case::regular_file(0o100_755, true, Some(0o755))]
    #[case::drops_setuid(0o104_755, true, Some(0o755))]
    #[case::drops_setgid_and_sticky(0o103_775, true, Some(0o775))]
    #[case::symlink(0o120_777, true, None)]
    #[case::directory(0o040_755, true, None)]
    #[case::zero_mode(0o100_000, true, None)]
    // Without the flag bit, the high bits are not a Unix mode, so they must be ignored.
    #[case::no_unix_extension_flag(0o100_755, false, None)]
    fn unix_mode_from_7z_entry_for(
        #[case] st_mode: u32,
        #[case] unix_extension: bool,
        #[case] expect: Option<u32>,
    ) {
        let flag = if unix_extension {
            SEVEN_ZIP_UNIX_EXTENSION
        } else {
            0
        };
        let entry = sevenz_rust2::ArchiveEntry {
            has_windows_attributes: true,
            windows_attributes: (st_mode << 16) | flag,
            ..Default::default()
        };
        assert_eq!(unix_mode_from_7z_entry(&entry), expect);
    }

    #[cfg(target_family = "unix")]
    #[rstest]
    #[case::tarball("project.tar.gz")]
    #[case::zip("project.zip")]
    fn archive_installer_keeps_symlinks(#[case] archive_name: &str) -> Result<()> {
        crate::test_log::init_logging();

        let td = tempdir()?;
        let archive_path = td.path().join(archive_name);
        write_archive(
            &archive_path,
            &[
                ("project/bin/tool-alias", "tool"),
                ("project/lib/current", "v1"),
                ("project/bin/dangling", "missing"),
                ("project/bin/v1", "../lib/v1"),
                ("project/bin/up", ".."),
                ("project/bin/via-up", "up/lib/v1"),
                ("project/bin/dangling-via-up", "up/lib/missing/deeper"),
                ("project/bin/via-dangling", "dangling/deeper"),
            ],
        )?;

        let install_root = td.path().join("installed");
        let installer = ArchiveInstaller::new(install_root.clone());
        installer.install(&Download {
            _temp_dir: tempdir()?,
            archive_path,
        })?;

        for (link, target) in [
            ("bin/tool-alias", "tool"),
            ("lib/current", "v1"),
            ("bin/dangling", "missing"),
            ("bin/v1", "../lib/v1"),
            ("bin/up", ".."),
            ("bin/via-up", "up/lib/v1"),
            ("bin/dangling-via-up", "up/lib/missing/deeper"),
            ("bin/via-dangling", "dangling/deeper"),
        ] {
            let path = install_root.join(link);
            let meta = fs::symlink_metadata(&path)
                .with_context(|| format!("{} should exist", path.display()))?;
            assert!(meta.file_type().is_symlink(), "{link} is a symlink");
            assert_eq!(
                fs::read_link(&path)?,
                PathBuf::from(target),
                "{link} target"
            );
        }
        assert!(install_root.join("bin/tool").is_file());
        assert!(install_root.join("lib/v1/data").is_file());

        Ok(())
    }

    // The `zip` crate refuses some of these links itself, before our own check sees them, so those
    // cases expect its error instead of ours.
    #[cfg(target_family = "unix")]
    #[rstest]
    #[case::absolute_tarball("project.tar.gz", "/etc/passwd", OUTSIDE_INSTALL_DIR)]
    #[case::absolute_zip("project.zip", "/etc/passwd", ZIP_SYMLINK_ESCAPES)]
    #[case::parent_dirs_tarball("project.tar.gz", "../../outside", OUTSIDE_INSTALL_DIR)]
    #[case::parent_dirs_zip("project.zip", "../../outside", OUTSIDE_INSTALL_DIR)]
    // The first link points at the install root, which is fine by itself. But the OS follows `up`
    // before it applies the `..` after it, so the second link points outside the root.
    #[case::chain_tarball("project.tar.gz", "up/../../outside", OUTSIDE_INSTALL_DIR)]
    #[case::chain_zip("project.zip", "up/../../outside", ZIP_PATH_ESCAPES)]
    #[case::broken_parent_dirs(
        "project.tar.gz",
        "missing/../../../outside",
        "uses `..` after a part that doesn't exist"
    )]
    #[case::broken_absolute("project.tar.gz", "/nonexistent/outside", OUTSIDE_INSTALL_DIR)]
    // We strip the top-level `project` dir when we install. So a link that climbs out of it and
    // comes back in by name stays inside the archive, but it points outside the install root.
    #[case::through_top_dir_tarball("project.tar.gz", "../../project/outside", OUTSIDE_INSTALL_DIR)]
    #[case::through_top_dir_zip("project.zip", "../../project/outside", OUTSIDE_INSTALL_DIR)]
    #[case::through_top_dir_to_a_file(
        "project.tar.gz",
        "../../project/bin/tool",
        OUTSIDE_INSTALL_DIR
    )]
    #[case::chain_through_top_dir_tarball(
        "project.tar.gz",
        "up/../project/outside",
        OUTSIDE_INSTALL_DIR
    )]
    #[case::chain_through_top_dir_zip("project.zip", "up/../project/outside", OUTSIDE_INSTALL_DIR)]
    fn archive_installer_rejects_symlinks_that_leave_the_install_root(
        #[case] archive_name: &str,
        #[case] target: &str,
        #[case] expect_err: &str,
    ) -> Result<()> {
        crate::test_log::init_logging();

        let td = tempdir()?;
        let archive_path = td.path().join(archive_name);
        write_archive(
            &archive_path,
            &[("project/bin/up", ".."), ("project/bin/escape", target)],
        )?;

        let install_root = td.path().join("installed");
        let installer = ArchiveInstaller::new(install_root.clone());
        let err = installer
            .install(&Download {
                _temp_dir: tempdir()?,
                archive_path,
            })
            .unwrap_err();
        let err = format!("{err:#}");
        assert!(err.contains(expect_err), "got error: {err}");
        // We check the whole archive before installing anything, so a bad link doesn't leave a
        // partial install behind.
        assert!(
            !install_root.exists(),
            "nothing was installed to {}",
            install_root.display(),
        );

        Ok(())
    }

    // With no single top-level dir, we install the temp dir itself, so that is the dir a link must
    // stay in.
    #[cfg(target_family = "unix")]
    #[test]
    fn archive_installer_rejects_symlinks_that_leave_the_install_root_with_no_top_level_dir(
    ) -> Result<()> {
        crate::test_log::init_logging();

        let td = tempdir()?;
        let archive_path = td.path().join("project.tar.gz");
        write_archive_with_files(
            &archive_path,
            &["bin/tool", "lib/v1/data"],
            &[("bin/escape", "../../outside")],
        )?;

        let install_root = td.path().join("installed");
        let installer = ArchiveInstaller::new(install_root.clone());
        let err = installer
            .install(&Download {
                _temp_dir: tempdir()?,
                archive_path,
            })
            .unwrap_err();
        let err = format!("{err:#}");
        assert!(err.contains(OUTSIDE_INSTALL_DIR), "got error: {err}");
        assert!(!install_root.exists());

        Ok(())
    }

    #[cfg(target_family = "unix")]
    #[rstest]
    #[case::loop_(&[("project/bin/a", "b"), ("project/bin/b", "a")], "failed to resolve the symlink")]
    #[case::link_to_broken_link(
        &[("project/bin/broken", "missing"), ("project/bin/x", "broken/../../outside")],
        "uses `..` after a part that doesn't exist",
    )]
    fn archive_installer_rejects_links_it_cannot_check(
        #[case] links: &[(&str, &str)],
        #[case] expect_err: &str,
    ) -> Result<()> {
        crate::test_log::init_logging();

        let td = tempdir()?;
        let archive_path = td.path().join("project.tar.gz");
        write_archive(&archive_path, links)?;

        let install_root = td.path().join("installed");
        let installer = ArchiveInstaller::new(install_root.clone());
        let err = installer
            .install(&Download {
                _temp_dir: tempdir()?,
                archive_path,
            })
            .unwrap_err();
        let err = format!("{err:#}");
        assert!(err.contains(expect_err), "got error: {err}");
        assert!(!install_root.exists());

        Ok(())
    }

    // The install name can have dots of its own, like `lua5.4`. Adding the member's extension must
    // keep every part of that name.
    #[rstest]
    #[case::dotted_name_on_windows("lua5.4", "lua5.4.exe", true, "lua5.4.exe")]
    #[case::dotted_name("tool.v2", "tool.v2.AppImage", false, "tool.v2.AppImage")]
    #[case::plain_name("tool", "tool.AppImage", false, "tool.AppImage")]
    #[case::name_already_has_the_extension("tool.exe", "tool.exe", true, "tool.exe")]
    #[case::name_has_the_extension_in_another_case("tool.EXE", "tool.exe", true, "tool.EXE")]
    // If the name ends in an extension we keep, like `--exe project.exe`, and the file has a
    // different one, we replace it. `project.exe.bat` would not run when you type `project` on
    // Windows.
    #[case::name_has_another_kept_extension_on_windows(
        "project.exe",
        "project.bat",
        true,
        "project.bat"
    )]
    #[case::name_has_another_kept_extension("project.exe", "project.jar", false, "project.jar")]
    #[case::name_has_exe_and_file_is_appimage(
        "project.exe",
        "project.AppImage",
        false,
        "project.AppImage"
    )]
    #[case::name_has_cmd_and_file_is_exe("project.cmd", "project.exe", true, "project.exe")]
    #[case::name_has_cmd_and_file_has_no_kept_extension(
        "project.cmd",
        "project",
        true,
        "project.cmd"
    )]
    #[case::name_has_ps1_and_file_has_no_kept_extension(
        "project.ps1",
        "project",
        true,
        "project.exe"
    )]
    #[case::name_has_kept_extension_in_another_case(
        "project.CMD",
        "project.exe",
        true,
        "project.exe"
    )]
    // An extension we don't keep is part of the name, so we leave it in place.
    #[case::name_has_unknown_extension("project.v2", "project.bat", true, "project.v2.bat")]
    #[case::name_has_archive_extension("project.zip", "project.bat", true, "project.zip.bat")]
    #[case::name_has_version_and_file_has_kept_extension(
        "lua5.4",
        "lua5.4.lua",
        false,
        "lua5.4.lua"
    )]
    fn exe_installer_adds_the_extension_to_the_install_name(
        #[case] exe: &str,
        #[case] member: &str,
        #[case] is_windows: bool,
        #[case] expect: &str,
    ) -> Result<()> {
        let td = tempdir()?;
        let installer = ExeInstaller::new(
            td.path().join(exe),
            false,
            false,
            exe.to_string(),
            is_windows,
        );
        assert_eq!(
            installer.maybe_munged_install_path(member)?,
            td.path().join(expect),
        );

        Ok(())
    }

    // A script needs its extension to run on Windows, and on other platforms the extension tells
    // the user what kind of file it is, so we keep it.
    #[rstest]
    #[case::bash("project.bash", false, "project.bash")]
    #[case::cjs("project.cjs", false, "project.cjs")]
    #[case::fish("project.fish", false, "project.fish")]
    #[case::js("project.js", false, "project.js")]
    #[case::ksh("project.ksh", false, "project.ksh")]
    #[case::lua("project.lua", false, "project.lua")]
    #[case::mjs("project.mjs", false, "project.mjs")]
    #[case::php("project.php", false, "project.php")]
    #[case::pl("project.pl", false, "project.pl")]
    #[case::ps1("project.ps1", false, "project.ps1")]
    #[case::rb("project.rb", false, "project.rb")]
    #[case::tcl("project.tcl", false, "project.tcl")]
    #[case::zsh("project.zsh", false, "project.zsh")]
    #[case::cmd_on_windows("project.cmd", true, "project.cmd")]
    #[case::vbs_on_windows("project.vbs", true, "project.vbs")]
    #[case::ps1_on_windows("project.ps1", true, "project.ps1")]
    #[case::unknown("project.bin", false, "project")]
    #[case::unknown_on_windows("project.bin", true, "project.exe")]
    fn exe_installer_install_path_extension(
        #[case] member: &str,
        #[case] is_windows: bool,
        #[case] expect: &str,
    ) -> Result<()> {
        let td = tempdir()?;
        let installer = ExeInstaller::new(
            td.path().join("project"),
            false,
            false,
            "project".to_string(),
            is_windows,
        );
        assert_eq!(
            installer.maybe_munged_install_path(member)?,
            td.path().join(expect),
        );

        Ok(())
    }

    #[cfg(target_family = "unix")]
    #[rstest]
    #[case::exact_exe_first(&["pkg/project.exe", "pkg/project.cmd"], "project.exe")]
    #[case::exact_exe_last(&["pkg/project.cmd", "pkg/project.vbs", "pkg/project.exe"], "project.exe")]
    #[case::partial_exe_last(&["pkg/project-v1.bat", "pkg/project-v1.exe"], "project.exe")]
    #[case::bat_over_cmd_and_vbs(&["pkg/project.vbs", "pkg/project.cmd", "pkg/project.bat"], "project.bat")]
    #[case::cmd_over_vbs(&["pkg/project.vbs", "pkg/project.cmd"], "project.cmd")]
    #[case::only_cmd(&["pkg/project.md", "pkg/project.cmd"], "project.cmd")]
    #[case::only_vbs(&["pkg/project.md", "pkg/project.vbs"], "project.vbs")]
    #[case::partial_cmd(&["pkg/project-v1.md", "pkg/project-v1.cmd"], "project.cmd")]
    #[case::partial_vbs(&["pkg/project-v1.md", "pkg/project-v1.vbs"], "project.vbs")]
    #[case::partial_exe_over_exact_cmd(&["pkg/project.cmd", "pkg/project-x86_64.exe"], "project.exe")]
    #[case::partial_exe_over_exact_bat(&["pkg/project.bat", "pkg/project-v1.exe"], "project.exe")]
    #[case::partial_bat_over_exact_vbs(&["pkg/project.vbs", "pkg/project-v1.bat"], "project.bat")]
    fn exe_installer_prefers_extensions_in_order_on_windows(
        #[case] members: &[&str],
        #[case] expect: &str,
    ) -> Result<()> {
        crate::test_log::init_logging();

        let td = tempdir()?;
        let archive_path = td.path().join("project.tar.gz");
        write_tarball(&archive_path, members, &[])?;

        let install_path = td.path().join("bin").join("project");
        let installer = ExeInstaller::new(
            install_path.clone(),
            false,
            false,
            "project".to_string(),
            true,
        );
        installer.install(&Download {
            _temp_dir: tempdir()?,
            archive_path,
        })?;
        assert!(td.path().join("bin").join(expect).is_file());
        assert_eq!(fs::read_dir(td.path().join("bin"))?.count(), 1);

        Ok(())
    }

    // An exact name still breaks a tie between files with the same extension. The two files have
    // different contents so we can tell which one was installed.
    #[rstest]
    #[case::exact_last(&["pkg/project-v1.exe", "pkg/project.exe"])]
    #[case::exact_first(&["pkg/project.exe", "pkg/project-v1.exe"])]
    fn exe_installer_prefers_an_exact_name_with_the_same_extension_on_windows(
        #[case] members: &[&str],
    ) -> Result<()> {
        crate::test_log::init_logging();

        let td = tempdir()?;
        let archive_path = td.path().join("project.tar.gz");
        let mut builder = binstall_tar::Builder::new(flate2::write::GzEncoder::new(
            File::create(&archive_path)?,
            flate2::Compression::default(),
        ));
        for name in members {
            let mut header = binstall_tar::Header::new_gnu();
            header.set_size(name.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            builder.append_data(&mut header, name, name.as_bytes())?;
        }
        builder.into_inner()?.finish()?;

        let install_path = td.path().join("bin").join("project");
        let installer = ExeInstaller::new(
            install_path.clone(),
            false,
            false,
            "project".to_string(),
            true,
        );
        installer.install(&Download {
            _temp_dir: tempdir()?,
            archive_path,
        })?;
        assert_eq!(
            fs::read_to_string(td.path().join("bin").join("project.exe"))?,
            "pkg/project.exe",
        );

        Ok(())
    }

    // A compressed file can hold several streams one after the other, and the file is all of them
    // put together. Reading only the first stream would install a cut off file.
    #[rstest]
    #[case::gz("project.gz")]
    #[case::bz2("project.bz2")]
    #[case::xz("project.xz")]
    #[case::zst("project.zst")]
    fn exe_installer_reads_every_stream_in_a_compressed_file(#[case] name: &str) -> Result<()> {
        crate::test_log::init_logging();

        let td = tempdir()?;
        let compressed_path = td.path().join(name);
        let mut compressed = vec![];
        for part in [&b"abc"[..], &b"defgh"[..]] {
            compressed.extend(compress(name, part)?);
        }
        fs::write(&compressed_path, compressed)?;

        let install_path = td.path().join("bin").join("project");
        let installer = ExeInstaller::new(
            install_path.clone(),
            false,
            false,
            "project".to_string(),
            false,
        );
        installer.install(&Download {
            _temp_dir: tempdir()?,
            archive_path: compressed_path,
        })?;
        assert_eq!(fs::read(&install_path)?, b"abcdefgh");

        Ok(())
    }

    // A compressed file can end with zero bytes of padding or other data after the last stream,
    // which `gunzip` and `bunzip2` ignore. We must not try to read that as another stream.
    #[rstest]
    #[case::gz_one_stream("project.gz", 1, vec![0; 7])]
    #[case::gz_two_streams("project.gz", 2, vec![0; 512])]
    #[case::bz2_one_stream("project.bz2", 1, vec![0; 7])]
    #[case::bz2_two_streams("project.bz2", 2, vec![0; 512])]
    // The padding is bigger than the read buffer here.
    #[case::gz_lots_of_padding("project.gz", 2, vec![0; 100_000])]
    #[case::gz_garbage("project.gz", 2, b"garbage".to_vec())]
    #[case::bz2_garbage("project.bz2", 2, b"garbage".to_vec())]
    // This data starts like a stream does, but only for the first byte.
    #[case::gz_garbage_with_first_magic_byte("project.gz", 1, b"\x1fgarbage".to_vec())]
    #[case::bz2_garbage_with_first_magic_byte("project.bz2", 1, b"Bgarbage".to_vec())]
    // The file ends partway through what could be a magic number.
    #[case::gz_ends_in_part_of_the_magic("project.gz", 1, b"\x1f".to_vec())]
    #[case::bz2_ends_in_one_byte_of_the_magic("project.bz2", 1, b"B".to_vec())]
    #[case::bz2_ends_in_two_bytes_of_the_magic("project.bz2", 1, b"BZ".to_vec())]
    fn exe_installer_ignores_data_after_the_last_stream(
        #[case] name: &str,
        #[case] streams: usize,
        #[case] trailer: Vec<u8>,
    ) -> Result<()> {
        crate::test_log::init_logging();

        let td = tempdir()?;
        let compressed_path = td.path().join(name);
        let mut compressed = vec![];
        let parts = [&b"abc"[..], &b"defgh"[..]];
        for part in &parts[..streams] {
            compressed.extend(compress(name, part)?);
        }
        compressed.extend(trailer);
        fs::write(&compressed_path, compressed)?;

        let install_path = td.path().join("bin").join("project");
        let installer = ExeInstaller::new(
            install_path.clone(),
            false,
            false,
            "project".to_string(),
            false,
        );
        installer.install(&Download {
            _temp_dir: tempdir()?,
            archive_path: compressed_path,
        })?;
        assert_eq!(fs::read(&install_path)?, parts[..streams].concat());

        Ok(())
    }

    // A stream after the padding is not something `gunzip` would read either, so we stop at the
    // padding and don't read it.
    #[rstest]
    #[case::gz("project.gz")]
    #[case::bz2("project.bz2")]
    fn exe_installer_stops_at_zero_padding(#[case] name: &str) -> Result<()> {
        crate::test_log::init_logging();

        let td = tempdir()?;
        let compressed_path = td.path().join(name);
        let mut compressed = compress(name, b"abc")?;
        compressed.extend([0; 4]);
        compressed.extend(compress(name, b"def")?);
        fs::write(&compressed_path, compressed)?;

        let install_path = td.path().join("bin").join("project");
        let installer = ExeInstaller::new(
            install_path.clone(),
            false,
            false,
            "project".to_string(),
            false,
        );
        installer.install(&Download {
            _temp_dir: tempdir()?,
            archive_path: compressed_path,
        })?;
        assert_eq!(fs::read(&install_path)?, b"abc");

        Ok(())
    }

    // Tools like `pbzip2` and `pigz` write a compressed tarball as several streams. Here the first
    // stream ends after the first entry, so the executable is only in the second stream.
    #[rstest]
    #[case::tar_gz("project.tar.gz")]
    #[case::tar_bz2("project.tar.bz2")]
    #[case::tar_xz("project.tar.xz")]
    #[case::tar_zst("project.tar.zst")]
    // We match extensions without regard to case when we pick an asset, so we have to be able to
    // unpack it too.
    #[case::upper_case_tar_gz("project.TAR.GZ")]
    #[case::mixed_case_tar_bz2("project.Tar.Bz2")]
    #[case::upper_case_tar_xz("project.TAR.XZ")]
    #[case::upper_case_tar_zst("project.TAR.ZST")]
    fn exe_installer_reads_every_stream_in_a_compressed_tarball(#[case] name: &str) -> Result<()> {
        crate::test_log::init_logging();

        let mut builder = binstall_tar::Builder::new(vec![]);
        for (path, data) in [("pkg/README", &b"readme"[..]), ("pkg/project", &b"abc"[..])] {
            let mut header = binstall_tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            builder.append_data(&mut header, path, data)?;
        }
        let tar = builder.into_inner()?;
        // Each entry is a 512 byte header plus its data padded to 512 bytes.
        let (first, rest) = tar.split_at(1024);

        let td = tempdir()?;
        let tarball_path = td.path().join(name);
        let mut compressed = compress(name, first)?;
        compressed.extend(compress(name, rest)?);
        fs::write(&tarball_path, compressed)?;

        let install_path = td.path().join("bin").join("project");
        let installer = ExeInstaller::new(
            install_path.clone(),
            false,
            false,
            "project".to_string(),
            false,
        );
        installer.install(&Download {
            _temp_dir: tempdir()?,
            archive_path: tarball_path,
        })?;
        assert_eq!(fs::read(&install_path)?, b"abc");

        Ok(())
    }

    // A compressed tarball can end with zero bytes of padding too. The tar reader stops at the
    // blocks that mark the end of a tarball, so it only reads the padding when those blocks are
    // missing, which we do here.
    #[rstest]
    #[case::tar_gz("project.tar.gz")]
    #[case::tar_bz2("project.tar.bz2")]
    fn archive_installer_ignores_zero_padding_after_the_last_stream(
        #[case] name: &str,
    ) -> Result<()> {
        crate::test_log::init_logging();

        let mut builder = binstall_tar::Builder::new(vec![]);
        let mut header = binstall_tar::Header::new_gnu();
        header.set_size(3);
        header.set_mode(0o644);
        header.set_cksum();
        builder.append_data(&mut header, "README", &b"abc"[..])?;
        let tar = builder.into_inner()?;
        // The entry is a 512 byte header plus its data padded to 512 bytes.
        let tar = &tar[..1024];

        let td = tempdir()?;
        let tarball_path = td.path().join(name);
        let mut compressed = compress(name, tar)?;
        compressed.extend([0; 512]);
        fs::write(&tarball_path, compressed)?;

        let install_root = td.path().join("installed");
        ArchiveInstaller::new(install_root.clone()).install(&Download {
            _temp_dir: tempdir()?,
            archive_path: tarball_path,
        })?;
        assert_eq!(fs::read(install_root.join("README"))?, b"abc");

        Ok(())
    }

    // When the next stream starts on the last byte of the reader's buffer, the buffer only has
    // part of its magic number, and we must still read the stream.
    #[test]
    fn multi_stream_reader_reads_a_stream_that_starts_at_the_end_of_the_buffer() -> Result<()> {
        let mut compressed = compress("project.gz", b"abc")?;
        let buffer_size = compressed.len() + 1;
        compressed.extend(compress("project.gz", b"def")?);

        let mut reader = MultiStreamReader::<flate2::bufread::GzDecoder<_>>::new(
            BufReader::with_capacity(buffer_size, &compressed[..]),
        );
        let mut out = vec![];
        reader.read_to_end(&mut out)?;
        assert_eq!(out, b"abcdef");

        Ok(())
    }

    // The same, but what starts on the last byte of the buffer only looks like a magic number for
    // that one byte, so it isn't a stream and we ignore it.
    #[test]
    fn multi_stream_reader_ignores_garbage_that_starts_at_the_end_of_the_buffer() -> Result<()> {
        let mut compressed = compress("project.gz", b"abc")?;
        let buffer_size = compressed.len() + 1;
        compressed.extend(b"\x1fgarbage");

        let mut reader = MultiStreamReader::<flate2::bufread::GzDecoder<_>>::new(
            BufReader::with_capacity(buffer_size, &compressed[..]),
        );
        let mut out = vec![];
        reader.read_to_end(&mut out)?;
        assert_eq!(out, b"abc");

        Ok(())
    }

    #[test]
    fn peek_reader_gives_back_what_it_peeked() -> Result<()> {
        // The buffer holds two bytes, so peeking at three has to take bytes out of the reader.
        let mut reader = PeekReader::new(BufReader::with_capacity(2, &b"abcdefg"[..]));
        assert_eq!(reader.peek(3)?, b"abc");
        assert_eq!(reader.peek(3)?, b"abc");

        let mut one = [0; 1];
        reader.read_exact(&mut one)?;
        assert_eq!(&one, b"a");
        assert_eq!(reader.peek(3)?, b"bcd");

        let mut rest = vec![];
        reader.read_to_end(&mut rest)?;
        assert_eq!(rest, b"bcdefg");
        assert_eq!(reader.peek(3)?, b"");

        Ok(())
    }

    // Here the reader's buffer is big enough, so a peek can look at it and take nothing out. But
    // it must not do that while bytes from an earlier peek are still waiting to be read.
    #[test]
    fn peek_reader_keeps_the_order_when_only_some_peeks_take_bytes() -> Result<()> {
        let mut reader = PeekReader::new(BufReader::with_capacity(4, &b"abcdefgh"[..]));
        assert_eq!(reader.peek(2)?, b"ab");

        let mut three = [0; 3];
        reader.read_exact(&mut three)?;
        assert_eq!(&three, b"abc");
        // One byte is left in the buffer, so this peek has to take bytes out.
        assert_eq!(reader.peek(3)?, b"def");

        let mut one = [0; 1];
        reader.read_exact(&mut one)?;
        assert_eq!(&one, b"d");
        assert_eq!(reader.peek(2)?, b"ef");

        let mut rest = vec![];
        reader.read_to_end(&mut rest)?;
        assert_eq!(rest, b"efgh");

        Ok(())
    }

    #[test]
    fn peek_reader_returns_fewer_bytes_at_the_end_of_the_data() -> Result<()> {
        let mut reader = PeekReader::new(BufReader::with_capacity(1, &b"ab"[..]));
        assert_eq!(reader.peek(3)?, b"ab");

        let mut rest = vec![];
        reader.read_to_end(&mut rest)?;
        assert_eq!(rest, b"ab");

        Ok(())
    }

    // The bzip2 magic number is three bytes, so the buffer can end after one or two of them.
    #[rstest]
    #[case::next_stream_with_one_byte_in_the_buffer(1, None, b"abcdef")]
    #[case::next_stream_with_two_bytes_in_the_buffer(2, None, b"abcdef")]
    #[case::garbage_with_one_byte_in_the_buffer(1, Some(&b"Bgarbage"[..]), b"abc")]
    #[case::garbage_with_two_bytes_in_the_buffer(2, Some(&b"BZgarbage"[..]), b"abc")]
    fn multi_stream_reader_checks_a_bzip2_magic_number_split_by_the_buffer(
        #[case] magic_bytes_in_buffer: usize,
        #[case] garbage: Option<&[u8]>,
        #[case] expect: &[u8],
    ) -> Result<()> {
        let mut compressed = compress("project.bz2", b"abc")?;
        let buffer_size = compressed.len() + magic_bytes_in_buffer;
        match garbage {
            Some(garbage) => compressed.extend(garbage),
            None => compressed.extend(compress("project.bz2", b"def")?),
        }

        let mut reader = MultiStreamReader::<bzip2::bufread::BzDecoder<_>>::new(
            BufReader::with_capacity(buffer_size, &compressed[..]),
        );
        let mut out = vec![];
        reader.read_to_end(&mut out)?;
        assert_eq!(out, expect);

        Ok(())
    }

    // A peek that fails partway has already taken bytes out of the reader. A retry must still see
    // them, and so must whatever reads after it.
    #[test]
    fn peek_reader_loses_nothing_when_a_peek_fails_and_is_retried() -> Result<()> {
        // With a one-byte buffer, the peek takes `a` and `b` and then hits the error.
        let mut reader = PeekReader::new(BufReader::with_capacity(
            1,
            FailsOnceReader::new(b"abcdef", 2),
        ));
        assert!(reader.peek(3).is_err());
        assert_eq!(reader.peek(3)?, b"abc");

        // Reading one byte at a time checks that we keep our place in the bytes we peeked at.
        let mut one = [0; 1];
        reader.read_exact(&mut one)?;
        assert_eq!(&one, b"a");
        reader.read_exact(&mut one)?;
        assert_eq!(&one, b"b");

        let mut rest = vec![];
        reader.read_to_end(&mut rest)?;
        assert_eq!(rest, b"cdef");

        Ok(())
    }

    // The same for the whole reader. The read fails in the middle of the second stream's magic
    // number, and when we read again we still get that stream.
    #[rstest]
    #[case::gz("project.gz", 1)]
    #[case::bz2_after_one_byte("project.bz2", 1)]
    #[case::bz2_after_two_bytes("project.bz2", 2)]
    fn multi_stream_reader_reads_the_next_stream_after_a_failed_peek(
        #[case] name: &str,
        #[case] magic_bytes_before_error: usize,
    ) -> Result<()> {
        let mut compressed = compress(name, b"abc")?;
        let fail_at = compressed.len() + magic_bytes_before_error;
        compressed.extend(compress(name, b"def")?);
        let source = BufReader::with_capacity(1, FailsOnceReader::new(&compressed, fail_at));

        let mut out = vec![];
        if matches!(Extension::from_path(Path::new(name))?, Some(Extension::Gz)) {
            let mut reader = MultiStreamReader::<flate2::bufread::GzDecoder<_>>::new(source);
            assert!(reader.read_to_end(&mut out).is_err());
            assert_eq!(out, b"abc");
            reader.read_to_end(&mut out)?;
        } else {
            let mut reader = MultiStreamReader::<bzip2::bufread::BzDecoder<_>>::new(source);
            assert!(reader.read_to_end(&mut out).is_err());
            assert_eq!(out, b"abc");
            reader.read_to_end(&mut out)?;
        }
        assert_eq!(out, b"abcdef");

        Ok(())
    }

    // Reads `data`, but the first read at offset `fail_at` fails. The next one carries on from
    // there.
    struct FailsOnceReader<'a> {
        data: &'a [u8],
        pos: usize,
        fail_at: usize,
        failed: bool,
    }

    impl<'a> FailsOnceReader<'a> {
        fn new(data: &'a [u8], fail_at: usize) -> Self {
            Self {
                data,
                pos: 0,
                fail_at,
                failed: false,
            }
        }
    }

    impl Read for FailsOnceReader<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.pos == self.fail_at && !self.failed {
                self.failed = true;
                return Err(io::Error::other("this read fails once"));
            }

            // We stop at `fail_at` so that a read can't skip over it.
            let mut end = self.data.len().min(self.pos + buf.len());
            if self.pos < self.fail_at {
                end = end.min(self.fail_at);
            }
            let len = end - self.pos;
            buf[..len].copy_from_slice(&self.data[self.pos..end]);
            self.pos = end;
            Ok(len)
        }
    }

    // `Read::read` may be called with an empty buffer. That must not look like the end of a stream.
    #[test]
    fn multi_stream_reader_handles_an_empty_read() -> Result<()> {
        let mut compressed = compress("project.gz", b"abc")?;
        compressed.extend(compress("project.gz", b"def")?);

        let mut reader = MultiStreamReader::<flate2::bufread::GzDecoder<_>>::new(&compressed[..]);
        assert_eq!(reader.read(&mut [])?, 0);
        let mut out = vec![];
        reader.read_to_end(&mut out)?;
        assert_eq!(out, b"abcdef");

        Ok(())
    }

    fn compress(name: &str, data: &[u8]) -> Result<Vec<u8>> {
        let mut out = vec![];
        match Extension::from_path(Path::new(name))? {
            Some(Extension::Gz | Extension::TarGz) => {
                let mut w = flate2::write::GzEncoder::new(&mut out, flate2::Compression::default());
                w.write_all(data)?;
                w.finish()?;
            }
            Some(Extension::Bz2 | Extension::TarBz2) => {
                let mut w = bzip2::write::BzEncoder::new(&mut out, bzip2::Compression::default());
                w.write_all(data)?;
                w.finish()?;
            }
            Some(Extension::Xz | Extension::TarXz) => {
                let mut w = xz2::write::XzEncoder::new(&mut out, 6);
                w.write_all(data)?;
                w.finish()?;
            }
            Some(Extension::Zst | Extension::TarZst) => {
                out = zstd::stream::encode_all(data, 0)?;
            }
            _ => return Err(anyhow!("no compressor for {name}")),
        }
        Ok(out)
    }

    // We only look at a member's extension to decide whether to keep it on the installed file. An
    // extension we don't know, like `.bin`, isn't one we keep, so it must not stop the install.
    #[cfg(target_family = "unix")]
    #[test]
    fn exe_installer_installs_a_member_with_an_unknown_extension() -> Result<()> {
        crate::test_log::init_logging();

        let td = tempdir()?;
        let archive_path = td.path().join("project.tar.gz");
        write_tarball(&archive_path, &["pkg/project.bin"], &[])?;

        let install_path = td.path().join("bin").join("project");
        let installer = ExeInstaller::new(
            install_path.clone(),
            false,
            false,
            "project".to_string(),
            false,
        );
        installer.install(&Download {
            _temp_dir: tempdir()?,
            archive_path,
        })?;
        assert!(install_path.is_file());

        Ok(())
    }

    // Zip and 7z files don't reliably record whether a member is executable, so on Unix every
    // member whose name starts with the project name is a partial match. Docs, man pages, configs
    // and shell completions often have names like that, and they can come before the real program
    // in the archive.
    #[cfg(target_family = "unix")]
    #[rstest]
    #[case::config_file(&["project.toml", "project-linux-amd64"], "project")]
    #[case::shell_completions(
        &[
            "completions/project.bash",
            "completions/project.fish",
            "project_linux_amd64",
        ],
        "project"
    )]
    #[case::man_page(&["project.1", "project_linux"], "project")]
    #[case::markdown(&["doc/project.md", "project-x86_64-unknown-linux-gnu"], "project")]
    #[case::versioned_name(&["project.toml", "project_1.2.3_linux_amd64"], "project")]
    #[case::compressed_man_page(&["man/project.1.gz", "project-linux"], "project")]
    #[case::script_when_there_is_nothing_better(&["project.toml", "project.sh"], "project.sh")]
    fn exe_installer_skips_non_programs_in_a_zip(
        #[case] members: &[&str],
        #[case] installed_as: &str,
    ) -> Result<()> {
        crate::test_log::init_logging();

        let td = tempdir()?;
        let bin = td.path().join("bin");
        install_exe_from_zip(td.path(), &bin.join("project"), members)?;

        let program = members.last().unwrap();
        assert_eq!(
            fs::read_to_string(bin.join(installed_as))?,
            *program,
            "installed {program} from the zip as {installed_as}",
        );

        Ok(())
    }

    // This pins down how names that are common in release archives are ranked when we can't tell
    // whether a member is executable.
    #[rstest]
    #[case::no_extension("project-linux-amd64", Some(0))]
    #[case::version("project-1.2.3", Some(0))]
    #[case::version_and_platform("project_1.2.3_linux_amd64", Some(0))]
    #[case::platform("project.x86_64", Some(0))]
    #[case::script("project.sh", Some(1))]
    #[case::completion("project.bash", Some(1))]
    #[case::exe("project.exe", Some(1))]
    #[case::markdown("project.md", None)]
    #[case::config("project.toml", None)]
    #[case::man_page("project.1", None)]
    #[case::compressed("project.1.gz", None)]
    #[case::archive("project.tar.gz", None)]
    #[case::pre_release("project-1.2.3-beta.1", None)]
    fn unix_partial_match_rank_for_unknown_exec_bit(
        #[case] file_name: &str,
        #[case] expect: Option<usize>,
    ) {
        assert_eq!(
            ExeInstaller::unix_partial_match_rank(file_name, None),
            expect,
            "rank for {file_name}",
        );
    }

    // When the only partial matches have extensions we don't know, it's better to fail than to
    // install a doc file as the program.
    #[cfg(target_family = "unix")]
    #[test]
    fn exe_installer_does_not_install_a_non_program_from_a_zip() -> Result<()> {
        crate::test_log::init_logging();

        let td = tempdir()?;
        let install_path = td.path().join("bin").join("project");
        let err = install_exe_from_zip(td.path(), &install_path, &["doc/project.md", "project.1"])
            .unwrap_err();
        assert!(
            err.to_string()
                .contains("could not find any files matching [project*]"),
            "unexpected error: {err:#}",
        );
        assert!(!install_path.exists());

        Ok(())
    }

    // A tarball does record whether a member is executable, so a partial match that isn't
    // executable is skipped, whatever its name.
    #[cfg(target_family = "unix")]
    #[test]
    fn exe_installer_skips_a_partial_match_that_is_not_executable() -> Result<()> {
        crate::test_log::init_logging();

        let td = tempdir()?;
        let archive_path = td.path().join("project.tar.gz");
        let mut builder = binstall_tar::Builder::new(flate2::write::GzEncoder::new(
            File::create(&archive_path)?,
            flate2::Compression::default(),
        ));
        for (name, mode) in [("project-docs", 0o644), ("project-linux", 0o755)] {
            let mut header = binstall_tar::Header::new_gnu();
            header.set_size(name.len() as u64);
            header.set_mode(mode);
            header.set_cksum();
            builder.append_data(&mut header, name, name.as_bytes())?;
        }
        builder.into_inner()?.finish()?;

        let install_path = td.path().join("bin").join("project");
        let installer = ExeInstaller::new(
            install_path.clone(),
            false,
            false,
            "project".to_string(),
            false,
        );
        installer.install(&Download {
            _temp_dir: tempdir()?,
            archive_path,
        })?;
        assert_eq!(fs::read_to_string(&install_path)?, "project-linux");

        Ok(())
    }

    // Each member's contents are its name, so a test can tell which one was installed.
    #[cfg(target_family = "unix")]
    fn install_exe_from_zip(dir: &Path, install_path: &Path, members: &[&str]) -> Result<()> {
        let archive_path = dir.join("project.zip");
        let mut zip = zip::ZipWriter::new(File::create(&archive_path)?);
        let options = zip::write::SimpleFileOptions::default();
        for name in members {
            zip.start_file(*name, options)?;
            zip.write_all(name.as_bytes())?;
        }
        zip.finish()?;

        let installer = ExeInstaller::new(
            install_path.to_path_buf(),
            false,
            false,
            "project".to_string(),
            false,
        );
        installer.install(&Download {
            _temp_dir: tempdir()?,
            archive_path,
        })
    }

    // Installing over an earlier install has to replace the old links, not write through them.
    #[cfg(target_family = "unix")]
    #[test]
    fn archive_installer_replaces_symlinks_on_reinstall() -> Result<()> {
        crate::test_log::init_logging();

        let td = tempdir()?;
        let archive_path = td.path().join("project.tar.gz");
        write_archive(&archive_path, &[("project/bin/tool-alias", "tool")])?;

        let install_root = td.path().join("installed");
        let installer = ArchiveInstaller::new(install_root.clone());
        for _ in 0..2 {
            installer.install(&Download {
                _temp_dir: tempdir()?,
                archive_path: archive_path.clone(),
            })?;
        }
        assert_eq!(
            fs::read_link(install_root.join("bin/tool-alias"))?,
            PathBuf::from("tool"),
        );

        Ok(())
    }

    // A link left by an earlier install must not let this install write outside the install root.
    // The chained case is why we resolve links with cap-std instead of looking at one link's
    // target.
    #[cfg(target_family = "unix")]
    #[rstest]
    #[case::absolute(&[("lib", "ABSOLUTE_OUTSIDE")])]
    #[case::relative(&[("lib", "../outside")])]
    #[case::chained(&[("share", "../outside"), ("lib", "share")])]
    fn archive_installer_does_not_write_through_an_existing_symlink(
        #[case] links: &[(&str, &str)],
    ) -> Result<()> {
        crate::test_log::init_logging();

        let td = tempdir()?;
        let archive_path = td.path().join("project.tar.gz");
        write_archive(&archive_path, &[])?;

        let outside = td.path().join("outside");
        create_dir_all(&outside)?;
        let install_root = td.path().join("installed");
        create_dir_all(&install_root)?;
        for (link, target) in links {
            let target = if *target == "ABSOLUTE_OUTSIDE" {
                outside.clone()
            } else {
                PathBuf::from(target)
            };
            symlink(target, install_root.join(link))?;
        }

        let installer = ArchiveInstaller::new(install_root.clone());
        let err = installer
            .install(&Download {
                _temp_dir: tempdir()?,
                archive_path,
            })
            .unwrap_err();
        let err = format!("{err:#}");
        assert!(err.contains("leads outside"), "got error: {err}");
        assert!(
            fs::read_dir(&outside)?.next().is_none(),
            "nothing was written to {}",
            outside.display(),
        );

        Ok(())
    }

    // We can't write through a link that doesn't resolve, so we say so instead of failing later
    // with a less clear error.
    #[cfg(target_family = "unix")]
    #[test]
    fn archive_installer_does_not_write_through_a_broken_symlink() -> Result<()> {
        crate::test_log::init_logging();

        let td = tempdir()?;
        let archive_path = td.path().join("project.tar.gz");
        write_archive(&archive_path, &[])?;

        let install_root = td.path().join("installed");
        create_dir_all(&install_root)?;
        symlink("missing", install_root.join("lib"))?;

        let installer = ArchiveInstaller::new(install_root.clone());
        let err = installer
            .install(&Download {
                _temp_dir: tempdir()?,
                archive_path,
            })
            .unwrap_err();
        let err = format!("{err:#}");
        assert!(err.contains("could not resolve"), "got error: {err}");

        Ok(())
    }

    // An archive link that stays inside the archive can lead outside the install root once it's
    // installed, if an existing link in the root moves it to a shallower dir. Here the archive's
    // `lib/v1/up` points to `../../bin/tool`, which is inside the archive. But `lib/v1` in the
    // install root is a link to `v1-real` one level up, so from there `../../bin/tool` is outside.
    #[cfg(target_family = "unix")]
    #[test]
    fn archive_installer_rejects_a_link_that_an_existing_link_moves_outside() -> Result<()> {
        crate::test_log::init_logging();

        let td = tempdir()?;
        let archive_path = td.path().join("project.tar.gz");
        write_archive(&archive_path, &[("project/lib/v1/up", "../../bin/tool")])?;

        let install_root = td.path().join("installed");
        create_dir_all(install_root.join("v1-real"))?;
        create_dir_all(install_root.join("lib"))?;
        symlink("../v1-real", install_root.join("lib").join("v1"))?;

        let installer = ArchiveInstaller::new(install_root.clone());
        let err = installer
            .install(&Download {
                _temp_dir: tempdir()?,
                archive_path,
            })
            .unwrap_err();
        let err = format!("{err:#}");
        assert!(
            err.contains("leads outside the install directory once it's installed"),
            "got error: {err}"
        );
        assert!(fs::symlink_metadata(install_root.join("v1-real").join("up")).is_err());

        Ok(())
    }

    // A link can also end up outside the install root after we install it. Here the archive's
    // `up` points to `z/b/../../y`, which is the archive's own `y`. But `z` in the install root is
    // a link to `.`, so `z/b` is made one level up from where the archive has it, and from there
    // `../../y` is outside. Entries are installed in name order, so `up` goes in before `z/b`
    // exists. It doesn't resolve yet, so only the check at the end catches it. There are two such
    // links, since we must not stop at the first one and leave the other behind.
    #[cfg(target_family = "unix")]
    #[test]
    fn archive_installer_rejects_a_link_that_a_later_entry_moves_outside() -> Result<()> {
        crate::test_log::init_logging();

        let td = tempdir()?;
        let archive_path = td.path().join("project.tar.gz");
        write_archive_with_files(
            &archive_path,
            &["project/z/b/f", "project/y"],
            &[
                ("project/up", "z/b/../../y"),
                ("project/up2", "z/b/../../y"),
            ],
        )?;
        fs::write(td.path().join("y"), "outside")?;

        let install_root = td.path().join("installed");
        create_dir_all(&install_root)?;
        symlink(".", install_root.join("z"))?;

        let installer = ArchiveInstaller::new(install_root.clone());
        let err = installer
            .install(&Download {
                _temp_dir: tempdir()?,
                archive_path,
            })
            .unwrap_err();
        let err = format!("{err:#}");
        assert!(
            err.contains("leads outside the install directory once it's installed"),
            "got error: {err}"
        );
        assert!(fs::symlink_metadata(install_root.join("up")).is_err());
        assert!(fs::symlink_metadata(install_root.join("up2")).is_err());
        assert_eq!(fs::read_to_string(td.path().join("y"))?, "outside");

        Ok(())
    }

    // A link that's already in the install dir and points inside it is safe to write through. Some
    // systems ship one, like Debian's `/usr/local/man -> share/man`, and users may make their own.
    #[cfg(target_family = "unix")]
    #[test]
    fn archive_installer_writes_through_an_existing_symlink_inside_the_install_root() -> Result<()>
    {
        crate::test_log::init_logging();

        let td = tempdir()?;
        let archive_path = td.path().join("project.tar.gz");
        write_archive(&archive_path, &[])?;

        let install_root = td.path().join("installed");
        create_dir_all(install_root.join("share").join("lib"))?;
        symlink(Path::new("share").join("lib"), install_root.join("lib"))?;

        let installer = ArchiveInstaller::new(install_root.clone());
        installer.install(&Download {
            _temp_dir: tempdir()?,
            archive_path,
        })?;

        assert!(fs::symlink_metadata(install_root.join("lib"))?
            .file_type()
            .is_symlink());
        assert!(install_root
            .join("share")
            .join("lib")
            .join("v1")
            .join("data")
            .is_file());

        Ok(())
    }

    // When an entry was a link in the last install and is a file in this one, we replace the link
    // with the file.
    #[cfg(target_family = "unix")]
    #[test]
    fn archive_installer_replaces_a_symlink_with_a_file_on_reinstall() -> Result<()> {
        crate::test_log::init_logging();

        let td = tempdir()?;
        let install_root = td.path().join("installed");

        let v1 = td.path().join("v1.tar.gz");
        write_archive(&v1, &[("project/bin/alias", "tool")])?;
        let v2 = td.path().join("v2.tar.gz");
        write_archive_with_files(
            &v2,
            &[
                "project/bin/alias",
                "project/bin/tool",
                "project/lib/v1/data",
            ],
            &[],
        )?;

        for archive_path in [v1, v2] {
            let installer = ArchiveInstaller::new(install_root.clone());
            installer.install(&Download {
                _temp_dir: tempdir()?,
                archive_path,
            })?;
        }

        let alias = install_root.join("bin").join("alias");
        assert!(fs::symlink_metadata(&alias)?.file_type().is_file());

        Ok(())
    }

    // Older versions of ubi installed a link to a directory as an empty directory, so a reinstall
    // finds one where the archive has a link. We replace it, and do the same for a file.
    #[cfg(target_family = "unix")]
    #[rstest]
    #[case::symlink(&["project/lib/v1/data"], &[("project/lib/current", "v1")])]
    #[case::file(&["project/lib/current"], &[])]
    fn archive_installer_replaces_an_empty_dir_in_the_way(
        #[case] files: &[&str],
        #[case] links: &[(&str, &str)],
    ) -> Result<()> {
        crate::test_log::init_logging();

        let td = tempdir()?;
        let install_root = td.path().join("installed");
        let current = install_root.join("lib").join("current");
        create_dir_all(&current)?;

        let archive_path = td.path().join("project.tar.gz");
        write_archive_with_files(&archive_path, files, links)?;
        ArchiveInstaller::new(install_root.clone()).install(&Download {
            _temp_dir: tempdir()?,
            archive_path,
        })?;

        let meta = fs::symlink_metadata(&current)?;
        if links.is_empty() {
            assert!(meta.is_file());
        } else {
            assert!(meta.file_type().is_symlink());
            assert!(current.join("data").is_file());
        }

        Ok(())
    }

    // A directory with files in it where the archive has a link or a file can't be replaced
    // without deleting the tree, so we fail before copying anything.
    #[cfg(target_family = "unix")]
    #[rstest]
    #[case::symlink(&["project/lib/v1/data"], &[("project/lib/current", "v1")], "symlink")]
    #[case::file(&["project/lib/current"], &[], "file")]
    fn archive_installer_fails_early_when_a_dir_is_in_the_way(
        #[case] v2_files: &[&str],
        #[case] v2_links: &[(&str, &str)],
        #[case] kind: &str,
    ) -> Result<()> {
        crate::test_log::init_logging();

        let td = tempdir()?;
        let install_root = td.path().join("installed");

        let v1 = td.path().join("v1.tar.gz");
        write_archive_with_files(&v1, &["project/lib/current/data"], &[])?;
        ArchiveInstaller::new(install_root.clone()).install(&Download {
            _temp_dir: tempdir()?,
            archive_path: v1,
        })?;

        let v2 = td.path().join("v2.tar.gz");
        let mut files = vec!["project/bin/new"];
        files.extend_from_slice(v2_files);
        write_archive_with_files(&v2, &files, v2_links)?;
        let err = ArchiveInstaller::new(install_root.clone())
            .install(&Download {
                _temp_dir: tempdir()?,
                archive_path: v2,
            })
            .unwrap_err();

        let current = install_root.join("lib").join("current");
        assert_eq!(
            err.to_string(),
            format!(
                "cannot install into {} because {} is a directory that is not empty, but the archive has a {kind} there; remove the directory and run ubi again",
                install_root.display(),
                current.display(),
            ),
        );
        // Without the check, the copy fails with a different message when it tries to remove the
        // dir. Whether bin/new was copied before that depends on the order the walk returns
        // entries in.
        assert!(current.join("data").is_file());
        assert!(!install_root.join("bin").exists());

        Ok(())
    }

    // A directory reached through an existing link that leads outside the install root is not
    // ours to remove or to tell the user to remove. The copy reports the link instead.
    #[cfg(target_family = "unix")]
    #[rstest]
    #[case::empty(false)]
    #[case::not_empty(true)]
    fn archive_installer_does_not_look_for_dirs_in_the_way_outside_the_root(
        #[case] has_a_file: bool,
    ) -> Result<()> {
        crate::test_log::init_logging();

        let td = tempdir()?;
        let install_root = td.path().join("installed");
        let outside = td.path().join("outside");
        create_dir_all(outside.join("current"))?;
        if has_a_file {
            fs::write(outside.join("current").join("data"), "abc")?;
        }
        create_dir_all(&install_root)?;
        std::os::unix::fs::symlink(&outside, install_root.join("lib"))?;

        let archive_path = td.path().join("project.tar.gz");
        write_archive_with_files(&archive_path, &["project/lib/current"], &[])?;
        let err = ArchiveInstaller::new(install_root.clone())
            .install(&Download {
                _temp_dir: tempdir()?,
                archive_path,
            })
            .unwrap_err();

        assert!(
            err.to_string()
                .contains("is a symlink that leads outside the install directory"),
            "{err}",
        );
        assert!(outside.join("current").is_dir());

        Ok(())
    }

    // Replacing a file needs write access to its directory. A user can own a file in a directory
    // they can't write to, like `/usr/local/bin`, and upgrading it used to work, so we fall back to
    // writing into the file. Root can always write to the directory, so as root this only checks
    // that the file is replaced.
    #[cfg(target_family = "unix")]
    #[rstest]
    #[case::replace_file(false)]
    #[case::copy_file_into_place(true)]
    fn writes_into_the_file_when_the_dir_is_read_only(#[case] copy: bool) -> Result<()> {
        crate::test_log::init_logging();

        let td = tempdir()?;
        let source = td.path().join("source");
        fs::write(&source, "new")?;
        fs::set_permissions(&source, Permissions::from_mode(0o755))?;

        let dir = td.path().join("bin");
        create_dir_all(&dir)?;
        let tool = dir.join("tool");
        // The old file is longer than the new one, so we can see that it was cut to the new length.
        fs::write(&tool, "old and longer")?;
        fs::set_permissions(&dir, Permissions::from_mode(0o555))?;

        let res = if copy {
            copy_file_into_place(&source, &tool)
        } else {
            replace_file(&tool, &mut open_file(&source)?)
        };
        fs::set_permissions(&dir, Permissions::from_mode(0o755))?;
        res?;

        assert_eq!(fs::read_to_string(&tool)?, "new");
        if copy {
            assert_eq!(tool.metadata()?.permissions().mode() & 0o777, 0o755);
        }
        assert_eq!(
            fs::read_dir(&dir)?.count(),
            1,
            "no temp file is left behind"
        );

        Ok(())
    }

    // Renaming over a file that is bind-mounted into a container fails with `EBUSY`, and then we
    // write into the file. We can't mount anything here, so we check the pieces on their own.
    #[cfg(target_family = "unix")]
    #[rstest]
    #[case::busy_and_a_file(io::ErrorKind::ResourceBusy, "file", true)]
    #[case::busy_and_a_symlink(io::ErrorKind::ResourceBusy, "link", false)]
    #[case::busy_and_nothing_there(io::ErrorKind::ResourceBusy, "missing", false)]
    #[case::another_error(io::ErrorKind::PermissionDenied, "file", false)]
    fn can_write_into_old_file_after_a_failed_rename(
        #[case] kind: io::ErrorKind,
        #[case] name: &str,
        #[case] expect: bool,
    ) -> Result<()> {
        let td = tempdir()?;
        fs::write(td.path().join("file"), "old")?;
        symlink(td.path().join("file"), td.path().join("link"))?;

        assert_eq!(
            can_write_into_old_file_after(&io::Error::from(kind), &td.path().join(name)),
            expect,
        );

        Ok(())
    }

    #[cfg(target_family = "unix")]
    #[rstest]
    #[case::without_permissions(None, 0o644)]
    #[case::with_permissions(Some(0o755), 0o755)]
    fn write_temp_file_into_replaces_the_content(
        #[case] mode: Option<u32>,
        #[case] expect_mode: u32,
    ) -> Result<()> {
        let td = tempdir()?;
        let tool = td.path().join("tool");
        // The old file is longer than the new one, so we can see that it was cut to the new length.
        fs::write(&tool, "old and longer")?;
        fs::set_permissions(&tool, Permissions::from_mode(0o644))?;

        let mut temp = NamedTempFile::new_in(td.path())?;
        temp.write_all(b"new")?;
        write_temp_file_into(temp, &tool, mode.map(Permissions::from_mode))?;

        assert_eq!(fs::read_to_string(&tool)?, "new");
        assert_eq!(tool.metadata()?.permissions().mode() & 0o777, expect_mode);
        assert_eq!(
            fs::read_dir(td.path())?.count(),
            1,
            "no temp file is left behind"
        );

        Ok(())
    }

    // For any other rename error we leave the old file alone, since writing into it can leave it
    // broken. We make the dir read-only once the temp file exists, so the rename fails. Root can
    // always rename the file, so as root this only checks that the file is replaced. We find out
    // whether we can write to the dir by trying, and not from the result, since writing into the
    // old file by mistake would also give us no error.
    #[cfg(target_family = "unix")]
    #[test]
    fn leaves_the_old_file_alone_when_the_rename_is_not_allowed() -> Result<()> {
        crate::test_log::init_logging();

        let td = tempdir()?;
        let dir = td.path().join("bin");
        create_dir_all(&dir)?;
        let tool = dir.join("tool");
        fs::write(&tool, "old")?;

        let mut temp = NamedTempFile::new_in(&dir)?;
        temp.write_all(b"new")?;
        fs::set_permissions(&dir, Permissions::from_mode(0o555))?;

        let probe = dir.join("probe");
        let can_write_to_dir = File::create(&probe).is_ok();
        if can_write_to_dir {
            fs::remove_file(&probe)?;
        }

        let res = move_temp_file_into_place(temp, &tool, None);
        fs::set_permissions(&dir, Permissions::from_mode(0o755))?;

        if can_write_to_dir {
            res?;
            assert_eq!(fs::read_to_string(&tool)?, "new");
        } else {
            assert!(res.is_err());
            assert_eq!(fs::read_to_string(&tool)?, "old");
        }

        Ok(())
    }

    // When we can write to neither the dir nor the file, the error should say both, since the dir
    // is usually the problem.
    #[cfg(target_family = "unix")]
    #[test]
    fn replace_file_error_names_the_dir_and_the_file() -> Result<()> {
        crate::test_log::init_logging();

        let td = tempdir()?;
        let dir = td.path().join("bin");
        create_dir_all(&dir)?;
        let tool = dir.join("tool");
        fs::write(&tool, "old")?;
        fs::set_permissions(&tool, Permissions::from_mode(0o444))?;
        fs::set_permissions(&dir, Permissions::from_mode(0o555))?;

        let res = replace_file(&tool, &mut &b"new"[..]);
        fs::set_permissions(&dir, Permissions::from_mode(0o755))?;

        // Root can write anywhere, so there's no error to check.
        if let Err(e) = res {
            assert_eq!(
                format!("{e}"),
                format!(
                    "could not create a file in the directory for {}, and failed to open it for \
                     writing",
                    tool.display()
                ),
            );
        }

        Ok(())
    }

    // With a link at the install path, writing into the file would write to whatever the link
    // points to, so we don't fall back to that.
    #[cfg(target_family = "unix")]
    #[test]
    fn does_not_write_through_a_symlink_when_the_dir_is_read_only() -> Result<()> {
        crate::test_log::init_logging();

        let td = tempdir()?;
        let outside = td.path().join("outside");
        fs::write(&outside, "outside")?;

        let dir = td.path().join("bin");
        create_dir_all(&dir)?;
        let tool = dir.join("tool");
        symlink(&outside, &tool)?;
        fs::set_permissions(&dir, Permissions::from_mode(0o555))?;

        let res = replace_file(&tool, &mut &b"new"[..]);
        fs::set_permissions(&dir, Permissions::from_mode(0o755))?;

        assert_eq!(fs::read_to_string(&outside)?, "outside");
        if res.is_err() {
            assert!(fs::symlink_metadata(&tool)?.file_type().is_symlink());
        } else {
            // As root, we can write to the dir, so the link is replaced.
            assert_eq!(fs::read_to_string(&tool)?, "new");
        }

        Ok(())
    }

    // We replace each file instead of writing into it. Writing into a read-only file from an
    // earlier install fails, and on Linux writing into a running executable fails with `Text file
    // busy`.
    #[cfg(target_family = "unix")]
    #[test]
    fn archive_installer_replaces_a_read_only_file_on_reinstall() -> Result<()> {
        crate::test_log::init_logging();

        let td = tempdir()?;
        let archive_path = td.path().join("project.tar.gz");
        write_archive(&archive_path, &[])?;

        let install_root = td.path().join("installed");
        create_dir_all(install_root.join("bin"))?;
        let tool = install_root.join("bin").join("tool");
        fs::write(&tool, "old")?;
        fs::set_permissions(&tool, Permissions::from_mode(0o444))?;
        // Root can write into a read-only file, so we also check that the file was replaced.
        let old_inode = tool.metadata()?.ino();

        let installer = ArchiveInstaller::new(install_root.clone());
        installer.install(&Download {
            _temp_dir: tempdir()?,
            archive_path,
        })?;

        assert_eq!(fs::read_to_string(&tool)?, "abc");
        assert_eq!(tool.metadata()?.permissions().mode() & 0o777, 0o755);
        assert_ne!(tool.metadata()?.ino(), old_inode);

        Ok(())
    }

    // Replacing the file also means we don't write through a hard link to it.
    #[cfg(target_family = "unix")]
    #[test]
    fn archive_installer_does_not_write_through_a_hard_link() -> Result<()> {
        crate::test_log::init_logging();

        let td = tempdir()?;
        let archive_path = td.path().join("project.tar.gz");
        write_archive(&archive_path, &[])?;

        let install_root = td.path().join("installed");
        create_dir_all(install_root.join("bin"))?;
        let tool = install_root.join("bin").join("tool");
        fs::write(&tool, "old")?;
        let other = td.path().join("other");
        fs::hard_link(&tool, &other)?;

        let installer = ArchiveInstaller::new(install_root.clone());
        installer.install(&Download {
            _temp_dir: tempdir()?,
            archive_path,
        })?;

        assert_eq!(fs::read_to_string(&tool)?, "abc");
        assert_eq!(fs::read_to_string(&other)?, "old");

        Ok(())
    }

    // A link at the path of a file we're installing is replaced, not written through, even when it
    // points outside the install dir.
    #[cfg(target_family = "unix")]
    #[test]
    fn archive_installer_does_not_write_through_a_symlink_at_a_file_path() -> Result<()> {
        crate::test_log::init_logging();

        let td = tempdir()?;
        let archive_path = td.path().join("project.tar.gz");
        write_archive(&archive_path, &[])?;

        let outside = td.path().join("outside");
        fs::write(&outside, "outside")?;
        let install_root = td.path().join("installed");
        create_dir_all(install_root.join("bin"))?;
        symlink(&outside, install_root.join("bin").join("tool"))?;

        let installer = ArchiveInstaller::new(install_root.clone());
        installer.install(&Download {
            _temp_dir: tempdir()?,
            archive_path,
        })?;

        let tool = install_root.join("bin").join("tool");
        assert!(fs::symlink_metadata(&tool)?.file_type().is_file());
        assert_eq!(fs::read_to_string(&outside)?, "outside");

        Ok(())
    }

    // If the archive's only top-level entry is a link, we must not follow it and copy whatever it
    // points to into the install root.
    // As above, the `zip` crate refuses this link itself.
    #[cfg(target_family = "unix")]
    #[rstest]
    #[case::tarball(
        "project.tar.gz",
        "top-level directory in the archive, project, is a symlink"
    )]
    #[case::zip("project.zip", ZIP_SYMLINK_ESCAPES)]
    fn archive_installer_does_not_follow_a_top_level_symlink(
        #[case] archive_name: &str,
        #[case] expect_err: &str,
    ) -> Result<()> {
        crate::test_log::init_logging();

        let td = tempdir()?;
        let outside = td.path().join("outside");
        create_dir_all(&outside)?;
        fs::write(outside.join("secret"), "abc")?;

        let archive_path = td.path().join(archive_name);
        let outside_str = outside.to_string_lossy();
        write_archive_with_files(&archive_path, &[], &[("project", outside_str.as_ref())])?;

        let install_root = td.path().join("installed");
        let installer = ArchiveInstaller::new(install_root.clone());
        let res = installer.install(&Download {
            _temp_dir: tempdir()?,
            archive_path,
        });
        let err = format!("{:#}", res.unwrap_err());
        assert!(err.contains(expect_err), "got error: {err}");
        assert!(!install_root.join("secret").exists());

        Ok(())
    }

    // Every archive gets the same two files, `project/bin/tool` and `project/lib/v1/data`, plus
    // the given `(name, target)` symlinks.
    #[cfg(target_family = "unix")]
    fn write_archive(path: &Path, links: &[(&str, &str)]) -> Result<()> {
        write_archive_with_files(path, &ARCHIVE_FILES, links)
    }

    #[cfg(target_family = "unix")]
    fn write_archive_with_files(path: &Path, files: &[&str], links: &[(&str, &str)]) -> Result<()> {
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
        {
            write_zip(path, files, links)
        } else {
            write_tarball(path, files, links)
        }
    }

    #[cfg(target_family = "unix")]
    const ARCHIVE_FILES: [&str; 2] = ["project/bin/tool", "project/lib/v1/data"];

    #[cfg(target_family = "unix")]
    const OUTSIDE_INSTALL_DIR: &str = "points outside the install directory";
    #[cfg(target_family = "unix")]
    const ZIP_SYMLINK_ESCAPES: &str = "Symlink target escapes the destination directory";
    #[cfg(target_family = "unix")]
    const ZIP_PATH_ESCAPES: &str = "Path escapes the destination directory";

    #[cfg(target_family = "unix")]
    fn write_tarball(path: &Path, files: &[&str], links: &[(&str, &str)]) -> Result<()> {
        let mut builder = binstall_tar::Builder::new(flate2::write::GzEncoder::new(
            File::create(path)?,
            flate2::Compression::default(),
        ));
        for name in files {
            let mut header = binstall_tar::Header::new_gnu();
            header.set_size(3);
            header.set_mode(0o755);
            header.set_cksum();
            builder.append_data(&mut header, name, &b"abc"[..])?;
        }
        for (name, target) in links {
            let mut header = binstall_tar::Header::new_gnu();
            header.set_entry_type(binstall_tar::EntryType::Symlink);
            header.set_size(0);
            header.set_mode(0o777);
            builder.append_link(&mut header, name, target)?;
        }
        builder.into_inner()?.finish()?;
        Ok(())
    }

    #[cfg(target_family = "unix")]
    fn write_zip(path: &Path, files: &[&str], links: &[(&str, &str)]) -> Result<()> {
        let mut zip = zip::ZipWriter::new(File::create(path)?);
        let options = zip::write::SimpleFileOptions::default().unix_permissions(0o755);
        for name in files {
            zip.start_file(name, options)?;
            zip.write_all(b"abc")?;
        }
        for (name, target) in links {
            zip.add_symlink(*name, *target, options)?;
        }
        zip.finish()?;
        Ok(())
    }

    // The contents are unpacked into a temp dir for every archive type, so an error reading it
    // should name that dir and should not say it was a tarball.
    #[test_log::test]
    fn archive_installer_read_error_names_the_temp_dir() -> Result<()> {
        let td = tempdir()?;
        let contents_dir = td.path().join("does-not-exist");

        let err = ArchiveInstaller::extracted_contents_top_level_dir(&contents_dir)
            .unwrap_err()
            .to_string();
        assert_eq!(
            err,
            format!(
                "could not read {} after unpacking the archive into it",
                contents_dir.display(),
            ),
        );

        Ok(())
    }

    // This tests a bug in the initial implementation where a tarball that just contained files
    // caused us to try to move its contents up to a directory that didn't exist.
    #[test_log::test]
    fn archive_installer_one_file_in_archive_root() -> Result<()> {
        let td = tempdir()?;
        let mut path_without_subdir = td.path().to_path_buf();
        path_without_subdir.push("project");
        let mut path_with_subdir = td.path().to_path_buf();
        path_with_subdir.extend(&["subdir", "project"]);

        for install_root in [path_without_subdir, path_with_subdir] {
            let installer = ArchiveInstaller::new(install_root.clone());
            installer.install(&Download {
                // It doesn't matter what we use here. We're not actually going to
                // put anything in this temp dir.
                _temp_dir: tempdir()?,
                archive_path: PathBuf::from("test-data/project-with-one-file.tar.gz"),
            })?;

            assert!(install_root.exists());
            assert!(install_root.is_dir());

            let exe = install_root.join("project");
            assert!(exe.exists());
            assert!(exe.is_file());
        }

        Ok(())
    }

    #[test_log::test]
    fn archive_installer_no_shared_root_path() -> Result<()> {
        let td = tempdir()?;
        let mut path_without_subdir = td.path().to_path_buf();
        path_without_subdir.push("project");
        let mut path_with_subdir = td.path().to_path_buf();
        path_with_subdir.extend(&["subdir", "project"]);

        for install_root in [path_without_subdir, path_with_subdir] {
            let installer = ArchiveInstaller::new(install_root.clone());
            installer.install(&Download {
                // It doesn't matter what we use here. We're not actually going to
                // put anything in this temp dir.
                _temp_dir: tempdir()?,
                archive_path: PathBuf::from("test-data/no-shared-root.tar.gz"),
            })?;

            assert!(install_root.exists());
            assert!(install_root.is_dir());

            let bin_dir = install_root.join("bin");
            assert!(bin_dir.exists());
            assert!(bin_dir.is_dir());

            let exe = bin_dir.join("project");
            assert!(exe.exists());
            assert!(exe.is_file());

            let readme = install_root.join("README.md");
            assert!(readme.exists());
            assert!(readme.is_file());
        }

        Ok(())
    }

    #[test_log::test]
    fn archive_installer_to_existing_tree() -> Result<()> {
        let td = tempdir()?;
        let mut path_without_subdir = td.path().to_path_buf();
        path_without_subdir.push("project");
        let mut path_with_subdir = td.path().to_path_buf();
        path_with_subdir.extend(&["subdir", "project"]);

        {
            let install_root = path_without_subdir;
            //, path_with_subdir] {
            let bin_dir = install_root.join("bin");
            create_dir_all(&bin_dir)?;

            let share_dir = install_root.join("share");
            create_dir_all(&share_dir)?;

            let installer = ArchiveInstaller::new(install_root.clone());
            installer.install(&Download {
                // It doesn't matter what we use here. We're not actually going to
                // put anything in this temp dir.
                _temp_dir: tempdir()?,
                archive_path: PathBuf::from("test-data/shared-root.tar.gz"),
            })?;

            assert!(install_root.exists());
            assert!(install_root.is_dir());

            let exe = bin_dir.join("project");
            assert!(exe.exists());
            assert!(exe.is_file());

            let rsrc = share_dir.join("resources.toml");
            assert!(rsrc.exists());
            assert!(rsrc.is_file());
        }

        Ok(())
    }
}
