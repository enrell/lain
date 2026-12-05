# Decisions

Reset on 2026-11-13. The earlier log is in git history
(`git log -p -- docs/advisor/decisions.md`).

## D-300 — a provider may give the operator a notice

2026-11-15, asked for by the owner. A provider that works can still have
something the operator should know: the lain-parser daemon reports a newer
model on its release channel. `Provider::notice()` returns one line (default
none); a component sends it as `notice` in its health output, the host keeps
the last one, and `ProviderInfo.notice` carries it to `GET /api/plugins` and
the plugins page. Additive on the component wire: old hosts ignore the field,
old components omit it, the recorded fixture is unchanged. The server never
acts on a notice and never downloads anything; the text is the provider's own
English sentence, like `describe` (D-285). `lain-release-model` builds its
line from `update` in the daemon's `GET /health` (lain-parser 1.4.0).

## D-301 — deleting a file leaves nothing behind

2026-11-20, asked for by the owner: deleting from the title page "is buggy,
gives no useful feedback, sometimes does not work and leaves the content on
disk, and what is deleted stays as a ghost in the interface". Three causes,
none of them an error the route reported (every delete answered 200):

- An import hardlinks or copies, so the torrent copy kept the bytes while
  the grab seeded or kept its data. `DELETE /api/items/{id}` now tells the
  acquire module, which drops that copy through `discard` (library files
  are never touched, D-112) and stops its seeding. Deleting one episode of
  a pack ends the pack's seeding: freeing the space the admin asked for
  wins over the seed goal.
- A monitored title read the deleted episode as missing and fetched it
  again. The unit is recorded in `Monitored.skipped` and is not wanted
  until the list is cleared (Acquire › Wanted, `w`). `skipped` is additive
  and server-owned on a write that omits it.
- A title whose every file is missing stayed on the lists. The owner's
  answer to Q-041 stands (missing means something only while the series
  exists); the client-side rule that implemented it was lost when paging
  moved to the server (D-283). `GET /api/catalog` and `GET /api/search`
  leave such a title out. The rows stay (D-068, D-073): nothing is
  hard-deleted, and a returning file lists the title again.

With the file go its subtitle sidecars, its own stills and the folders it
leaves empty (never the library's folder, never a folder holding anything
else). The answer carries `removal` so a client says what happened: bytes
freed, downloads stopped, "not wanted again", or that another hard link
still holds the bytes. A delete while the library's folder is unreachable
is refused (409) instead of answering 200 for a file that would come back
with the disk. Not done: a list of hidden titles for admins, and purging
long-missing rows (D-068's deferred retention question).

## D-302 — metadata is its own pass, not a scan phase

2026-11-27, asked for by the owner: "you must separate enrich from scan".
A scan of 872 files walked, identified and committed in about 100 ms, then
spent minutes in its `enrich` phase asking Kitsu, AniList, Jikan and TVMaze
about titles none of them can know (personal clips), about 0.7 s
each, every scan: "nothing found" is only cached when every provider
answered, and for a day.

- The scan ends at commit. `Scanner` runs the backfill on its own thread
  (`lain-enrich`) with its own status (`ScanStatus.enrich`, `EnrichStatus`)
  and event (`enrich-state`); a scan may start while it runs, and a pass
  asked for meanwhile runs once after it. `POST /api/library/enrich`
  (manager) starts one. The `enrich` scan phase and
  `progress.enrich_total/enrich_done` are gone; `stats.enriched` stays,
  always 0, for older clients.
- `Library.local_metadata` ("Fetch metadata online" off): the library's
  items are enriched like a private library's (D-268), from `.nfo` only.
  Default off, so every existing library keeps fetching.
- An item every network provider answered "unknown" for is remembered
  (`m\0<item>` in the metadata cache table) and left out of later
  backfills until one asks with `retry`; a skipped (failed) provider
  never makes a miss, and a manual `POST /api/catalog/{id}/enrich` always
  asks. Items of local-only libraries are never remembered (a file read).

## D-303 — books: EPUB, PDF, MOBI and AZW3 in the read module

2026-11-27, asked for by the owner: "full book support ... EPUB, PDF (our
own library written from scratch in Rust), MOBI (converted to EPUB) and
AZW3 (likewise). Online search stays out". This answers DESIGN-v2 §12 Q4
and amends D-085 (which left `pdf` unread) and D-195 ("no PDF").

- The read module (D-154) reads `manga`, `comic` and now `book`: its
  capabilities are `lain.comic.pages@1` and `lain.book.manifest@1`, its
  routes `/api/items/{id}/pages*` and `/api/items/{id}/book*`, so
  disabling it unmounts both.
- No online metadata for books, ever (D-308). Audiobooks stay out (D-016).
- The web saves books for offline reading like comics (the manifest,
  chapters and their resources, or a PDF's pages at 1536 px, which the
  service worker serves at any width asked).
- The desktop and Android apps read PDF books in their page readers
  (`/pages`) and reflowable books natively: the desktop lays the
  sanitized chapter out in GPUI (its own HTML-to-blocks reader,
  `apps/desktop/src/book.rs`), Android shows it in a WebView with
  JavaScript, file and content access off (`LainCore::book_chapter`
  gives it absolute, token-carrying resource URLs and
  `lain-chapter://n#anchor` links). Both save the same virtual pages as
  the web (`book_progress_at`/`book_position_of`). A book downloaded to
  the device is read from its own file with `lain-read` (Android inlines
  its pictures as `data:` URIs for the WebView; PDFs are drawn on the
  device at 1536 px), so both apps read books with no server.

## D-304 — `lain-pdf`, an in-tree PDF library

2026-11-27, the owner's order (D-303). A workspace crate with no crate
beyond `miniz_oxide` (DEFLATE, PNG) and `sha2` (the AES-256 revision's
hash): the file structure with xref tables and streams, object streams,
incremental updates and a rebuild by scanning when the xref is broken; the
standard security handler for the empty user password (RC4, AES-128/256,
MD5 in-tree); the stream filters, a JPEG decoder and encoder, a JPEG 2000
decoder (Part 1: JP2 and raw codestreams, every progression and code-block
mode, both wavelets, palettes), PNG, CCITT G3/G4 and JBIG2; TrueType, CFF (CID-keyed too) and Type 1 font programs,
the standard encodings and the Adobe Glyph List; simple, composite and
Type 3 fonts with CMaps; colour spaces, functions, shadings (meshes
included), tiling patterns, transparency groups, soft masks, optional
content and annotation appearances; an exact-area anti-aliased
rasterizer with a stroker. A page is drawn as a picture (`render_page`,
then JPEG when pictures cover most of it, else PNG), so every client reads
PDFs the way it reads comic pages.

- Fonts a PDF names without embedding are drawn with installed
  look-alikes (`font::system`: URW base 35 first, the standard 14's metric
  clones; then Liberation, the usual Windows and macOS names, DejaVu). The
  Docker image installs `font-urw-base35`; with none installed, the
  manifest warns `fonts-missing` and the text is not drawn.
- Work is bounded: an operator budget and a deadline per page, capped
  images, pages, decoded streams and nesting; hostile input is a typed
  error, never a panic. Rendered pages are cached in memory (128 MB).

## D-305 — EPUB, and MOBI/AZW3 converted to EPUB

2026-11-27 (D-303). An EPUB is read in place (container, package
document, EPUB 3 navigation or NCX, IDPF and Adobe font obfuscation). A
MOBI (MOBI 6/7, PalmDOC and HUFF/CDIC) or AZW3 (KF8, joint files
included) is converted to an EPUB 3 in memory and served exactly like an
EPUB; the conversion is deterministic and takes tens of milliseconds.
DRM (encrypted MOBI records, or an EPUB whose content documents use an
encryption other than font obfuscation) is refused as `drm-protected`.

- A chapter is sanitized on the server: rebuilt as HTML from an
  allowlist of elements and attributes; scripts, handlers, forms, frames
  and every URL leaving the book are dropped; links between chapters carry
  `data-lain-chapter`/`data-lain-anchor`; resources point at the
  resource route; the chapter's stylesheets are inlined with their URLs
  rewritten. Chapters and resources are served with
  `Content-Security-Policy: sandbox …` and the web shows them in a frame
  that runs no script.
- Converted books are kept in memory (bounded, 512 MB with PDFs), never
  written to the data dir: nothing to back up (D-197) or clean (D-301).

## D-306 — the `book` kind, its routes and the readers

2026-11-27 (D-303). A library type `book` (`epub`, `pdf`, `mobi`, `azw3`);
`auto` (D-270) takes them too. The book identifier
(`lain-identify-book`) runs before the comic and anime ones (composition
version 11 adopts it into saved documents) and declines every other
extension, so the parity fixture does not move; the kind is always
`book`. Routes (D-169, conformance `read/00-read.json`):
`GET /api/items/{id}/book` (the manifest), `/book/chapters/{n}` (a
sanitized chapter), `/book/res/{*path}` (a resource, `?token=` like
pages); a PDF book is read through `/api/items/{id}/pages` (sizes in
points) and `/pages/{n}?w=` (rendered `w` pixels wide). The web reads a
PDF with the comic engine (ReaderBase) and a reflowable book with a
reader of its own: paged in columns or scrolled, contents, text size,
font, colours, spacing and margins (personal, applied at once), and the
reading keys of D-086. Integrations may send `book` (D-266); `lain watch`
refuses it like a comic.

## D-307 — reading progress of books in virtual pages

2026-11-27 (D-303), amending D-085's page/page-count rule for reflowable
books only: a page there depends on the screen, so progress is counted in
virtual pages of 1024 characters (`BOOK_PAGE_CHARS`): `position_sec` is
the 1-based page, fractional to keep the exact place, `duration_sec` the
book's page count, so "page 183 of 512" reads the same on every client.
Characters are counted by a versioned rule (`text@1`: non-whitespace
characters of the sanitized chapter's body), named in the manifest's
`count_rule`. A PDF keeps D-085's real pages.

## D-308 — book metadata comes from the book only

2026-11-27 (D-303). The enrich pass (D-302) asks `lain-metadata-book`, a
local provider like `.nfo` files, for a book's own title, description
(`synopsis`), subjects (`genres`) and year; `book` items are local-only
whatever their library says, and never remembered as misses. The overlay
stays as D-032 froze it: authors, language and publisher are in the
`/book` manifest. Covers come from the book (its cover image, or a PDF's
first page) through the thumbnail route.

## D-309 — `auto` libraries take books

2026-11-27 (D-303, D-270). `auto` is "a folder that holds more than one
kind", so it takes the four book formats with the video and comic ones.
An existing `auto` library imports the books (and PDFs) its folder holds
on its next scan.

## D-310 — every card in its own picture's shape

2026-11-28 (owner report; replaces the parts of TitleGrid). A grid of
titles is one grid: an upright poster or cover takes one column, a wide
still two (the whole row on a phone), in the set's order, as the Android
app lays them out. Rails keep one height, each card as wide as its own
picture. A card starts in the shape known before its picture loads and
takes the measured one once it has: an upright cover was boxed in a wide
frame when its overlay said "cover" or its library's stills guessed
wide, and the grid in two labelled parts ("Posters and covers",
"Widescreen") read as two lists.

## D-311 — a rename that changes the title keeps its id by size

2026-11-28 (D-019). A new location that matches no vanished row by
logical identity adopts the one vanished row of its library with the
same size, when exactly one new location and one vanished row share it.
`Show 3.mkv` renamed `Show - 03.mkv` (a film read as episode 3) used to
leave the old row missing, as a second title holding the progress. Rows
that are both present never merge.

## D-312 — the player holds the screen as the picture stands

2026-11-28 (owner report). The player's screen setting has four ways:
as the picture stands (default: a tall clip upright, a wide one on its
side, nothing forced before the first frame), as the device is held (the
sensor, all four ways), always sideways, always upright. A picture can be
turned by quarters (R, kept per file) for a clip filmed on its side; the
turn counts in the shape the screen follows. Android asks the activity
for the orientation; the web player locks the screen in full screen where
the browser can, and an upright phone's band takes the picture's shape.


## D-313 — "Recently added" is when a file arrived, kept across scans

2026-11-29 (owner report). A scan wrote every row again with its own time
as `updated_at`, so after any rescan every title had the same time and
"Recently added" (the library order, the home rows) fell back to title
order. A row now keeps its time when a scan finds it again, moved or
renamed included, and the time is the earlier of the first sighting and
the file's modification time: that repairs the rows a rescan restamped,
and counts a file copied with its old time kept as old. The wire name
stays `updated_at`. The library browser opens newest first; a search's
results still open by title, and a sort the viewer picks is kept.

## D-314 — ASS subtitles keep their placement as WebVTT cue settings

2026-12-03 (owner report: overlapping subtitles, and lines from an
earlier moment showing with the current ones, when rendering with the
server). ffmpeg's ASS-to-WebVTT conversion drops the style and `\pos`
placement, so a sign meant for a corner and the episode title and the
dialogue all landed as bottom-centred cues, and a long sign looked like
a line stuck from the past. Extraction now pulls ASS/SSA out as ASS and
`lain-subtitle` renders it: style placement becomes cue settings
(`line`, `position`, `align`), bold and italic survive as tags, the
`\pos`/`\p1` confusion that lost positioned signs is fixed, and cues are
shifted into the session's timeline for a seeked start. Simultaneous
cues are legitimate ASS and are kept; only exact duplicates, vector
drawings and unreadable syllable piles go. The extraction profile moved
to `subs-vtt-v4` so cached v3 files are not served. Checked against the
reported Erai-raws episodes: the title pair stacks in its corner and
top signs keep their height.

## D-315 — server-rendered effects hide their startup latency four ways

2026-12-03 (owner, "all combined"). Transcoding with a server-side
Anime4K effect cannot be a stream copy — compressed packets carry no
frames to shade — so decode, shade and re-encode it is; measured on the
owner's RTX the shader compute, not the memory copies, is the cost
(~4x realtime worst case, well ahead of playback), and zero-copy
CUDA↔Vulkan interop does not run on this ffmpeg build. What the viewer
perceives is the fixed startup wait, so: (1) hybrid fast-start — a
plain lane of the same options opens beside the effect session and
playback starts on it, swapping to the enhanced session in place when it
opens (same zero-based timeline, the clock never moves); the lane joins
a matching plain session rather than doubling work, and a failed effect
session leaves the plain picture playing with a note; (2) pre-warm —
the item page starts the effect session it can predict (default tracks,
resume position, no viewer hold) when the policy renders on the server,
so a play press often joins a session already open; a browse that goes
nowhere costs a bounded slice of GPU before the idle timeout; (3)
effect sessions encode 2-second HLS segments instead of 6, cutting the
first-segment wait measured ~2.4s to ~1.7s; (4) the player polls status
fast at startup. A Vulkan-decoder build or ffmpeg 8 remains an open,
small (~7%) further win.

## D-316 — private libraries seal themselves after five minutes away (Android)

2026-12-04 (owner, "no session loss, no library leaks"). The Android
client's offline cache outlived the app's lifetime, so a private
library's rows and art survived a kill-and-reopen with no network —
mature content one tap from the launcher. The session token is the
user's convenience and stays; the library content is the liability and
goes. The app stamps when it was backgrounded; on return, past five
minutes the private libraries lock as if never opened: their cached
rows and transient art are purged from the offline store, in-memory
catalog state is dropped so nothing can flash, and they ask for the
PIN again. Under five minutes nothing changes — an app switch to copy
a password must not punish. The purge is keyed by which libraries were
private, so a library made private while away is sealed too. Verified
by the FFI cache tests (`private_purge_removes_private_rows_and_art`)
and the emulator device workflow.

## D-317 — effects render where the user picks: this device or the server GPU

2026-12-04 (owner, "let me choose the device or the RTX"). Anime4K was
silently a device-only shader on Android while the web already rendered
on the server, and the server side was assumed even when the device
could not keep up. The renderer is now a per-device preference next to
the effect itself: `device` keeps the Media3 shader chain and original
delivery; `server` asks for a session with the effect burned in, and
the device shaders turn off so the frames are not processed twice.
Changing either the effect or the renderer rebuilds the session at the
current position; returning to device rendering restores the original
delivery unless the user picked a quality by hand. The FFI's
`playTranscoded` carries the effect id; a player that renders on the
server simply passes it. The web's server-renderer policy is unchanged.

## D-318 — visual tagging is opt-in per library, models download on demand

2026-12-04 (owner, "not the default, activatable in the interface").
JoyTag/Haruka-style visual tagging ships off: a library's tagger is
`off` until the operator picks `joytag` or `haruka` in the library
settings, and the model artifacts download from HuggingFace on first
use rather than riding in the install. Manager attempts are refused
(400); it is an operator's choice because it costs disk, download and
GPU/CPU. Tagging runs over `POST /api/library/tag` and per item over
`POST /api/catalog/{id}/tag`, and a library with a visual tagger stops
inheriting the noisy scraped genres from integration imports — the
synopsis and existing canonical visual tags, posters and covers are
kept. The import overlay's item id joins paths the way the scan walks
them, or the overlay and the scan disagree on Windows and the
enrichment reads as missing.

## D-319 — effects render on the server by default

2026-12-05 (owner, "most devices can't run Anime4K locally, make the
server the default"). D-317's choice stays, but its default flips: a
viewer who never picked renders on the server, on Android (the
`video_effect_renderer` preference) and on the web (`renderOn` absent
now means `server`, and a choice of this device is stored explicitly).
A server that cannot render one (no effect renderer, an HDR source)
still answers with the plain session and the reason, and the player
then renders on the device for that play, saying why (0.4.1).

## D-320 — the Android admin dashboard mirrors the web's admin pages

2026-12-05 (owner, "implement the admin dashboard on Android"). One
"Server" screen, reached from Settings, with the web's admin pages in
one column: the scan and its metadata pass, visual tagging (D-318), each
library's tagger, the transcode sessions running for anyone (with
Stop) and the accounts (role, active). It runs the same routes and
gates: a manager sees the scan and the metadata pass only (D-296), and
an account's own row cannot be changed from it. It polls as the web
does (1.5 s while something runs, else 10 s) rather than adding event
types. Libraries' folders, users' passwords and library access, the
transcoding policy, plugins, integrations and acquisition stay on the
web for now.
