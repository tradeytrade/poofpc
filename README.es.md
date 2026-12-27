<p align="center">
  <img src="assets/logo-256.png" width="128" alt="Logotipo de PoofPC: un pequeño monitor que se deshace en una nube">
</p>

<h1 align="center">PoofPC</h1>

<p align="center"><b>Un PC diminuto de usar y tirar. Ciérralo y, puf, desaparece.</b></p>

<p align="center">
  <a href="https://github.com/tradeytrade/poofpc/actions/workflows/ci.yml"><img src="https://github.com/tradeytrade/poofpc/actions/workflows/ci.yml/badge.svg?branch=main" alt="Estado de CI"></a>
  <a href="https://github.com/tradeytrade/poofpc/releases/latest"><img src="https://img.shields.io/github/v/release/tradeytrade/poofpc" alt="Última versión"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/tradeytrade/poofpc" alt="Licencia MIT"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-3fc1a5" alt="Windows 10 y 11">
</p>

<p align="center"><a href="README.md">English</a> · Español</p>

![Un terminal y un explorador de archivos abiertos en el escritorio de PoofPC, con los mismos archivos](docs/terminal-and-explorer-es.png)

PoofPC es una pequeña aplicación para Windows que parece un ordenador propio, con escritorio, terminal y explorador de
archivos. Úsala para curiosear un repositorio, probar comandos o hacer un desastre. Al cerrarla se borra todo lo que has
creado dentro.

**[⬇ Descargar PoofPC.exe](https://github.com/tradeytrade/poofpc/releases/latest/download/PoofPC.exe)** · Windows 10
u 11 de 64 bits · sin instalación · sin permisos de administrador · sin telemetría

> El archivo no está firmado, así que Windows SmartScreen puede mostrar un aviso. Elige **Más información → Ejecutar de
> todas formas** si confías en él. Puedes comprobar su
> [SHA-256](https://github.com/tradeytrade/poofpc/releases/latest/download/PoofPC.exe.sha256) o
> [compilarlo tú](#compílalo-tú).

## Qué ofrece

- **De usar y tirar.** Cada ventana es un `C:\` nuevo que desaparece al cerrarla.
- **Un terminal** con historial, autocompletado con Tab, copiar y pegar, y Ctrl+C para cancelar.
- **Un explorador de archivos** con ordenación, copiar, cortar, pegar, cambiar nombre, eliminar y un visor de texto. Va
  sincronizado con el terminal.
- **Clonación rápida con Git** de repositorios públicos, con progreso en directo y botón para cancelar.
- **Ligero.** Un solo `.exe` pequeño que casi no usa CPU en reposo.
- **Inglés y español**, según el idioma del sistema y con cambio manual.

| Escritorio vacío | Clonando un repositorio |
|---|---|
| ![El escritorio de PoofPC con cuatro iconos y una barra de tareas](docs/desktop-es.png) | ![Clonación de rust-lang/rust en curso, con barra de progreso y botón Cancelar](docs/clone-es.png) |

## Primeros pasos

1. Descarga y abre `PoofPC.exe`.
2. Haz doble clic en **Terminal** y escribe:

   ```text
   mkdir demo
   cd demo
   echo Hola > hola.txt
   git clone https://github.com/octocat/Hello-World
   dir
   ```

3. Haz doble clic en **Archivos** para ver las mismas carpetas.
4. Cierra la ventana. Puf.

Los comandos de Git necesitan [Git para Windows](https://git-scm.com). Todo lo demás funciona sin él.

## Comandos

| Comando | Qué hace |
|---|---|
| `help` | Muestra la lista de comandos |
| `dir`, `ls` | Lista una carpeta |
| `cd` | Cambia de carpeta |
| `mkdir` | Crea carpetas |
| `rmdir` | Borra una carpeta vacía; `rmdir /s` incluye su contenido |
| `type`, `cat` | Muestra un archivo de texto, hasta 1 MB |
| `echo` | Escribe texto; `>` lo guarda en un archivo y `>>` lo añade |
| `copy`, `move`, `ren`, `del` | Copia, mueve, cambia el nombre y borra |
| `tree` | Muestra las carpetas en árbol |
| `cls` | Limpia la pantalla |
| `ipconfig` | Muestra una dirección privada inventada, indicada como simulada |
| `git` | `clone`, `status`, `log`, `diff`, `branch`, `checkout`, `pull` |
| `exit` | Cierra el terminal |

`git clone` descarga solo la última versión de la rama principal, que es mucho más rápido. Añade `--full-history` para
bajarlo todo. Solo funcionan los repositorios `https://` públicos y se acepta una lista corta de opciones.

## Cómo funciona el borrado

Tus archivos están en `%LOCALAPPDATA%\PoofPC\sessions\<id aleatorio>\files`, que la aplicación muestra como `C:\`.

- **Al cerrar la ventana,** esta desaparece al momento. PoofPC detiene el trabajo en curso, termina los procesos de Git y
  borra la sesión.
- **Si PoofPC falla o se fuerza su cierre,** el siguiente inicio borra lo que quedó. Nunca toca una sesión abierta en otra
  ventana de PoofPC.
- **Antes de borrar,** comprueba que la carpeta está justo dentro de su propia carpeta `sessions`, que no es un enlace,
  que tiene un nombre aleatorio válido y que contiene la marca de PoofPC. Los enlaces dentro de una sesión se quitan sin
  tocar aquello a lo que apuntan.

Es un borrado normal, **no un borrado seguro**. Un programa de recuperación podría recuperar los archivos.

## Limitaciones

- **PoofPC no es una máquina virtual ni un entorno aislado de seguridad.** No aísla programas. Nunca ejecuta archivos de
  una sesión, así que no puedes instalar ni abrir programas dentro.
- El terminal tiene sus propios comandos. No es `cmd` ni PowerShell: no hay tuberías, comodines ni scripts.
- No se pueden arrastrar archivos desde Windows ni hacia Windows.
- Git no admite repositorios privados, `push`, submódulos ni Git LFS.
- Los enlaces simbólicos nunca se siguen, y los que hay en los repositorios se convierten en archivos de texto.
- Necesita un controlador gráfico con OpenGL 2.1 o posterior, que falta en algunas máquinas virtuales y escritorios
  remotos.
- **Solo se ha probado en Windows 11.** En Windows 10 debería funcionar, pero nadie lo ha probado aún. Se agradecen los
  comentarios.
- Si se fuerza el cierre de PoofPC en el instante en que crea una sesión, puede quedar una carpeta casi vacía.

### ¿PoofPC o Espacio aislado de Windows?

Resuelven problemas distintos. **Para ejecutar un programa del que no te fías, usa Espacio aislado de Windows, no PoofPC.**

| | PoofPC | Espacio aislado de Windows |
|---|---|---|
| Aísla los programas de tu PC | **No** | Sí, con una máquina virtual |
| Ejecuta programas | No | Sí |
| Sirve para | Curiosear repositorios, probar comandos, archivos temporales | Probar software desconocido |
| Edición de Windows | Cualquier Windows 10 u 11, también Home | Pro, Enterprise o Education |
| Preparación | Ninguna | Activar una característica de Windows; requiere virtualización y permisos de administrador |
| Contenido al cerrar | Se borra | Se borra |

## Rendimiento medido

Versión 0.1.0 compilada en modo release, en Windows 11 con un Intel Core i5-12400F, 16 GB de RAM y una NVIDIA RTX 3060.
Tus resultados serán distintos. Los fotogramas se midieron en una pantalla de 60 Hz, así que 60 fps es el máximo que podía
mostrar.

| Qué | Resultado |
|---|---|
| Ventana visible tras abrir | 171–172 ms (235 ms la primera vez) |
| CPU en reposo, durante 20 segundos | menos del 0,1 % de un núcleo |
| Memoria en reposo | 66 MB (59 MB privados) |
| Listar y ordenar 50.000 archivos | 0,1–0,3 s, en segundo plano |
| Desplazarse por 50.000 archivos | 60 fps; el 99 % de los fotogramas en 17,0 ms, el peor en 18,0 ms |
| Durante los primeros 12 s de clonar `rust-lang/rust` | 60 fps; el 99 % de los fotogramas en 17,0 ms, el peor en 18,2 ms |
| Ventana cerrada tras pulsar cerrar | 14–18 ms |
| Sesión borrada y aplicación terminada, sesión vacía | 90–92 ms |
| Cerrar durante una clonación, con 50.000 archivos en la sesión | ventana cerrada en 52 ms, Git detenido en 61 ms, todo borrado en 5,4 s |
| Tamaño del `.exe` | 7,7 MB |

Clonar `rust-lang/rust` entero tardó entre 26 y 32 segundos, y borrarlo, entre 16 y 20. Tras cerrar una sesión tan grande, PoofPC
sigue borrando en segundo plano y sin ventana hasta terminar.

## Compílalo tú

Necesitas [Rust](https://rustup.rs) estable con las herramientas MSVC.

```powershell
git clone https://github.com/tradeytrade/poofpc
cd poofpc
cargo build --release
.\target\release\poofpc.exe
```

## Ideas para el futuro

Son ideas, no promesas:

- Comodines como `*.txt` en `dir`, `copy` y `del`
- Guardar un archivo de la sesión en tu PC real, cuando lo pidas
- Búsqueda en el explorador
- Un ejecutable firmado

Las sugerencias son bienvenidas en las [incidencias](https://github.com/tradeytrade/poofpc/issues). Consulta
[CONTRIBUTING.md](CONTRIBUTING.md) para ayudar y [SECURITY.md](SECURITY.md) para informar de un problema de seguridad
(ambos en inglés).

## Licencia

[MIT](LICENSE)
