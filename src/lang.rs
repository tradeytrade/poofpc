//! User-visible text. Both languages sit side by side where the text is used.

use crate::command_line::ParseError;
use crate::fsops::FsError;
use crate::git::Refusal;
use crate::vpath::PathError;
use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    En,
    Es,
}

impl Lang {
    pub fn of_system() -> Self {
        const SPANISH: u16 = 0x0a;
        // SAFETY: the function takes no arguments and cannot fail.
        let id = unsafe { GetUserDefaultUILanguage() };
        if id & 0x3ff == SPANISH {
            Lang::Es
        } else {
            Lang::En
        }
    }

    pub fn t<'a>(self, en: &'a str, es: &'a str) -> &'a str {
        match self {
            Lang::En => en,
            Lang::Es => es,
        }
    }

    pub fn path_error(self, e: &PathError) -> String {
        match e {
            PathError::Outside => self.t(
                "That path is outside this computer.",
                "Esa ruta está fuera de este ordenador.",
            ),
            PathError::Unc => self.t(
                "Network paths are not available here.",
                "Las rutas de red no están disponibles aquí.",
            ),
            PathError::OtherDrive => self.t(
                "Only drive C: exists here.",
                "Aquí solo existe la unidad C:.",
            ),
            PathError::Device => self.t(
                "That name is reserved by Windows.",
                "Ese nombre está reservado por Windows.",
            ),
            PathError::Stream => self.t(
                "Names cannot contain ':'.",
                "Los nombres no pueden contener ':'.",
            ),
            PathError::InvalidName => self.t("That name is not valid.", "Ese nombre no es válido."),
            PathError::Link => self.t(
                "Links are not followed here.",
                "Aquí no se siguen los enlaces.",
            ),
            PathError::Io(kind) => return kind.to_string(),
        }
        .to_owned()
    }

    pub fn fs_error(self, e: &FsError) -> String {
        match e {
            FsError::Path(e) => return self.path_error(e),
            FsError::Io(e) => return e.to_string(),
            FsError::Root => self.t(
                "C:\\ itself cannot be changed.",
                "No se puede modificar C:\\.",
            ),
            FsError::NotFound => self.t(
                "The file or folder does not exist.",
                "El archivo o la carpeta no existe.",
            ),
            FsError::NotEmpty => self.t(
                "The folder is not empty. Use rmdir /s to delete it with its contents.",
                "La carpeta no está vacía. Usa rmdir /s para borrarla con su contenido.",
            ),
            FsError::IsFolder => self.t("That is a folder.", "Eso es una carpeta."),
            FsError::NotFolder => self.t("That is not a folder.", "Eso no es una carpeta."),
            FsError::Exists => self.t(
                "Something with that name already exists.",
                "Ya existe algo con ese nombre.",
            ),
            FsError::IntoItself => self.t(
                "A folder cannot be placed inside itself.",
                "Una carpeta no puede ir dentro de sí misma.",
            ),
            FsError::GitInternal => self.t(
                "Only Git may write inside .git.",
                "Solo Git puede escribir dentro de .git.",
            ),
            FsError::Binary => self.t(
                "This is not a text file.",
                "Esto no es un archivo de texto.",
            ),
            FsError::Cancelled => self.t("Cancelled.", "Cancelado."),
        }
        .to_owned()
    }

    pub fn parse_error(self, e: &ParseError) -> String {
        match e {
            ParseError::UnclosedQuote => self
                .t("A quote is not closed.", "Falta cerrar unas comillas.")
                .to_owned(),
            ParseError::Unsupported(c) => format!(
                "'{c}' {}",
                self.t("is not supported here.", "no está disponible aquí.")
            ),
            ParseError::BadRedirect => self
                .t(
                    "Write one file name after > or >>.",
                    "Escribe un nombre de archivo después de > o >>.",
                )
                .to_owned(),
        }
    }

    pub fn git_refusal(self, e: &Refusal) -> String {
        match e {
            Refusal::NoSubcommand => {
                self.t("Usage: git ", "Uso: git ").to_owned()
                    + "clone | status | log | diff | branch | checkout | pull"
            }
            Refusal::Subcommand(s) => format!(
                "git {s}: {}",
                self.t(
                    "not available. Try clone, status, log, diff, branch, checkout or pull.",
                    "no disponible. Prueba clone, status, log, diff, branch, checkout o pull.",
                )
            ),
            Refusal::Flag(f) => format!(
                "{f}: {}",
                self.t(
                    "this option is not allowed.",
                    "esta opción no está permitida."
                )
            ),
            Refusal::MissingValue(f) => format!(
                "{f}: {}",
                self.t("needs a valid value.", "necesita un valor válido.")
            ),
            Refusal::Url => self
                .t(
                    "Only public https:// repositories can be cloned.",
                    "Solo se pueden clonar repositorios https:// públicos.",
                )
                .to_owned(),
            Refusal::Argument(a) => format!(
                "{a}: {}",
                self.t(
                    "this argument is not allowed.",
                    "este argumento no está permitido."
                )
            ),
        }
    }
}
