# Tool spec — Graphics

**Crate:** `tool-graphics` · **Priority:** P1 (owner's request, 2026-10-15) · **Status:** implemented

## 1. Purpose

The picture chores that come up next to code: look at an image from the
project, convert it to another format, scale it for a README, pad it onto a
canvas, make a favicon or a multi-size `.ico` from a logo, pull the frames
out of an icon, and the basic colour adjustments. Everything runs locally
with the `image` crate; nothing is uploaded.

## 2. Opening a picture

- Click a picture in the editor's project tree (`png`, `jpg`, `jpeg`,
  `webp`, `bmp`, `gif`, `ico`): the editor hands it to the graphics tool
  instead of showing bytes (`hs_core::sniff::is_image_path`).
- Sidebar → **Open Image…**, or the Graphics card on the Home tab.
- A tab shows one picture; opening a second picture reuses a tab with no
  pending operations or opens another.

## 3. Operations

Operations stack on the original and are listed in the sidebar, each with
a remove button; **Remove Last** and **Remove All** undo. The picture is
re-rendered from the original whenever the list changes
(`tool_graphics::ops::apply_all`).

| Group | Operations |
|---|---|
| Transform | Resize to a width and height (keep aspect), scale by a factor, extend the canvas by padding on each side with a fill colour, crop (with a **placeholder on the canvas**: Select on Canvas shows a rectangle with grips and rule-of-thirds guides; drag inside to move, an edge or corner to resize, outside to draw a new one; the X/Y/W/H boxes follow and Apply crops; the grip is judged from the press position and the rectangle is clamped to the current picture), rotate 90°/180°/270°, flip horizontally/vertically |
| Adjust | Brightness, contrast, hue rotation, saturation, blur, sharpen (unsharp mask) as **live sliders**: moving one re-renders the picture (a preview layer on top of the committed operations, debounced 60 ms); Apply commits that slider's value as an operation and resets it; Save As / Save ICO commit the preview first. Grayscale and Invert are toggles (on/off state shown, a second click removes the operation) |
| Icons | Pick a frame of a multi-size ICO to edit; build a multi-size ICO (16–256 px, PNG-compressed entries) from the current picture |
| Export | Save as PNG, JPEG (quality), WebP, BMP, GIF or ICO |

The canvas shows the picture on a checkerboard (transparency), with Fit,
100% and zoom buttons in the toolbar, and the info line
`original → current · size · file name`.

The sidebar is laid out on aligned rows (`Rows`, one `egui::Grid` per
section: a fixed label column, the controls, an Apply column) under small
group headings; long control rows wrap inside their column so the panel
never grows. The Adjust group uses `slider_block`: label, current value and
Apply on one line, the slider full width underneath, with a visible rail
on dark themes.

## 4. AI assistant

The `hs_ui::ai_assistant::AssistantPanel` (toolbar **AI Assistant**, quick
actions Explain This Image, Suggest Edits, Best Export Format)
receives the picture's metadata and the operation list, never the pixels,
so it can suggest what to do ("make it 512 px wide, then sharpen") for the
user to apply by hand. Insert is disabled in this tool.

## 5. Print and Snip

Print… exports the current rendering as an HTML page with the picture
embedded (PNG, Base64); Snip captures the tab as it is on screen.

## 6. Tests

`ops.rs` has known-answer and round-trip tests: geometry (resize with one
side 0, scale, extend, crop clamping, rotation), colour (grayscale,
saturation, invert, chained operations), every encoder decoding back to
the same size, multi-size ICO assembly and frame extraction.

## Addendum (2026-10-17): one tab per image

Opening an image gives it **its own tab**. A Graphics tab that already
holds a picture no longer claims the next file opened — `uri_affinity`
answers only while the tab is empty — so Open Image… on a loaded tab opens
a second one beside it rather than replacing the work in front of you.
Opening a file that is already open focuses that tab instead of making a
duplicate, which falls out of the same rule: the tab holding that path
claims it. Both paths go through `Services::open`, so a file arriving from
elsewhere in the app behaves the same way. Owner's requirement, 2026-10-17.

## Addendum (2026-10-19): four tools in one activity

The Graphics activity is being split into **Image**, **Icon**, **Diagram
Editor** and **Diagram Generator**, with a permanent dashboard home tab and an
activity sidebar that lists all four plus a scrollable Recent section. The
picture editor described above becomes the Image tab; the Icon tab keeps the
ICO operations and adds colour-key transparency. The diagram suite is specified
separately in [diagrams.md](diagrams.md); it is two releases (flowchart and
architecture first, ERD and sequence plus imports second). This addendum only
records the split: the existing image operations and their tests remain the
Image tab's behaviour.

**Implemented 2026-10-19:** the activity shell, the dashboard and Recent list,
the separate Image and Icon tabs with the settings in an in-pane panel, and
Convert to Icon. Colour-key transparency and the diagram panes are pending.

## Addendum (2026-10-22): the picture goes to the assistant, and pictures from prompts

**Pictures in questions.** `hs_core::ai::Message` carries `images:
Vec<ImagePart>` (MIME type and bytes). Every provider's request builder
sends them: an OpenAI-compatible service gets a content array with
`image_url` data URIs, Anthropic a base64 `image` block, Gemini an
`inline_data` part, Bedrock an `image` block, and 1min.AI an asset upload
(`POST /api/assets`, multipart built by hand since the workspace's reqwest
has no `multipart` feature) whose key goes into
`promptObject.attachments.images`. The picture tab sets
`AssistantPanel::attachment` to a PNG of what is shown, downscaled to
1024 px on a side and encoded once per render (`render_version`), so
"Explain this Image" describes the picture rather than its dimensions.

**Generate Picture.** The assistant column of a picture tab opens with a
Generate Picture form: provider (only kinds whose `generates_images()` is
true - 1min.AI), image model (Stability AI's Stable Diffusion XL 1.0,
`stable-diffusion-xl-1024-v1-0`, by default - owner's choice; any 1min.AI
image model name can be typed, and an SDXL model gets one of its nine fixed
sizes, the closest in aspect to the current picture), the prompt, and
"Use the current picture
as the source". `hs_core::ai::generate_image` posts `IMAGE_GENERATOR`
(prompt, aspect ratio from the current size) or, with a source,
`IMAGE_VARIATOR` (the uploaded asset's key and the prompt) to
`/api/features`, then downloads `aiRecord.temporaryUrl`. The bytes are
written as a draft under `HyperStackData/graphics/drafts/images/` and the
tab loads that file like any picture, so Undo, Save As and Convert to
Icon all apply. Chat and pictures may come from different providers: the
chat uses the assistant's provider, the form its own.

**Edit, Enhance and Upscale (2026-10-22, split 2026-10-23).** The form
has four jobs (`hs_core::ai::ImageJob`), each with its own model field:
**Generate** as above; **Edit** sends the current picture and the prompt as
`IMAGE_VARIATOR` - Dzine by default, the documented 1min.AI variator that
takes a prompt, with a Strength slider sent as `structure_match`
(inverted), `style_intensity` and `image_strength` so Dzine and any
Stability-style model both read it; **Enhance** and **Upscale** are
described below. 1min.AI documents
no image-to-image route for Stable Diffusion XL, so the owner's request to
edit with SDXL 1.0 is met as closely as the service allows: SDXL stays the
generation model and the edit model is a typed field. The result lands as
a draft like a generated picture, so the edited or enhanced picture is a
new tab beside the original.

**Upscale is not Enhance (owner's rule, 2026-10-23).** Until this date
every backend's "Enhance" ran an upscaler, which is the wrong operation
under the right name, and there was no way to ask for the other one.
They are now two jobs with two cards of settings:

- **Upscale** makes more pixels and leaves the picture alone: a
  super-resolution model, and how much bigger as either a **ratio** or a
  **target width and height**, because servers take one shape or the
  other (Fooocus and the Extras route a multiple of the source, ComfyUI's
  `ImageScale` a size). `ImageWorkflow::upscale_target` and
  `upscale_ratio` answer whichever a backend needs; a 0 axis in the size
  keeps the source's own value there.
- **Enhance** makes a better picture at the same size: a low-denoise
  refiner pass (**Refiner Strength**, **Refiner Steps**) and the server's
  face restorer (**Restore Faces**, **Restorer Strength**). It never
  resizes.

Per backend: on a **WebUI** an Upscale is `extra-single-image` with
`resize_mode` 0 and `upscaling_resize`, or 1 with `upscaling_resize_w/h`,
while an Enhance is img2img at the refiner's `denoising_strength` with
`restore_faces`, falling back to `extra-single-image` at a resize of 1
with `gfpgan_visibility`/`codeformer_visibility` when the refiner is 0.
On **ComfyUI** they are two workflows: `COMFY_UPSCALE`
(`UpscaleModelLoader` → `ImageUpscaleWithModel` → `ImageScale`) and
`COMFY_ENHANCE` (`VAEEncode` → `KSampler` at the refiner denoise →
`VAEDecode`), each with its own slot on the provider page, and
`{{scale_by}}` joins the placeholders for a workflow that prefers
`ImageScaleBy`. On **SwarmUI** both are init-image passes, the Upscale at
the larger size and the Enhance at the source's. On **InvokeAI** the
`esrgan` node is the Upscale and the `i2l` img2img graph the Enhance. On
**Fooocus** `Upscale (1.5x|2x)` against `Vary (Subtle)`. On **1min.AI**
`IMAGE_UPSCALER` against `IMAGE_VARIATOR` held close to the source, since
the service has no restoration feature of its own.

**Self-hosted image servers (2026-10-22).** The same four jobs run on a
server of the user's own, added in Settings → AI Assistant under Image
Providers (`hs_core::ai_local`, owner's request): the **Stable Diffusion
WebUI API** kind (AUTOMATIC1111, SD.Next, Forge, or a Stability Matrix
package of one of them; `/sdapi/v1/txt2img`, `img2img` with
`denoising_strength` = Strength, `extra-single-image` with the provider's
upscaler and factor; `--api-auth` as Basic), **ComfyUI** (also SwarmUI's
`/ComfyBackendDirect` and Stability Matrix's package; `/upload/image`,
`/prompt`, polling `/history`, `/view`; driven by a workflow in the API
JSON form with `{{prompt}}`-style placeholders - built-in ones for the
four jobs, `ai_local::COMFY_*`, or the user's own pasted per job),
**SwarmUI** (`/API/GetNewSession`, `GenerateText2Image` with `initimage`
+ `initimagecreativity`; Upscale is an init-image pass at the target
size, Enhance one at the source's size), **InvokeAI** (`/api/v2/models/` to resolve the model
record, a small graph - `main_model_loader`/`compel` or
`sdxl_model_loader`/`sdxl_compel_prompt` by the model's base, `noise`,
`denoise_latents`, `i2l` for edits and enhancements, `l2i`; `esrgan` for
Upscale - queued
through `/api/v1/queue/default/enqueue_batch` and polled) and **Fooocus**
behind Fooocus-API (`/v1/generation/text-to-image` with an SDXL preset
size, `/v2/generation/image-upscale-vary` as Vary Subtle/Strong or
Upscale 1.5x/2x). Every provider of these kinds carries an
`ImageWorkflow` (checkpoint, negative prompt, steps, CFG, sampler,
scheduler, seed, the Upscale card's model, mode, ratio and target size,
the Enhance card's refiner and restorer, ComfyUI workflows, extra JSON
merged into every body), edited on the provider's page; the Graphics form
shows a Checkpoint field (empty = the provider's) instead of a 1min.AI
model id and no model row for a self-hosted Upscale, which runs the
upscale model rather than a checkpoint. A provider saved before these
settings existed reads back with the working defaults, because
`ImageWorkflow` carries a container-level `serde(default)`
(`an_older_provider_gains_the_new_image_settings`). The request shapes follow the
projects' own API documentation as read on 2026-10-22. None of the servers
is installed on the build machine, so they are exercised against **mock
servers** (`crates/hs-core/tests/ai_local_mock.rs`: a std-thread HTTP/1.1
server per test answering the documented shapes) that check every field
this client sends - txt2img/img2img/upscale bodies and Basic auth for the
WebUI; the multipart upload, `/prompt` workflow with the server's first
checkpoint, `/history` polling and `/view` download for ComfyUI; the
session, `swarm_token` cookie and init-image creativity for SwarmUI; the
SD-1 and SDXL graphs, `i2l`, `esrgan` and the queue poll for InvokeAI; the
preset sizes and Vary/Upscale methods for Fooocus; that an Enhance never
resizes and an Upscale always does, on all five; plus the extra JSON
merge and server-error reporting. `f32` settings are rounded to four
decimals at the JSON boundary (`ai_local::tidy`), so a Strength of 0.7 is
sent as `0.7`. A live run against a real server remains the owner's
check. A self-hosted job may take minutes on a CPU: its client waits
twenty.

**Dashboard and sidebar (2026-10-22).** The Functions row's buttons carry
the same glyph as the What To Do tiles (`Function::action_icon`: Open
Image…, Open Icon…, New Diagram…, New Generation…), and a left click on
the sidebar's Image row opens a menu with Open Image… and New Image…, the
same two the right click offers, rather than guessing which was meant.

The four rows are drawn with `hs_ui::form::list_row`, the row the Devtools
and Settings sidebars use (owner's request, 2026-10-23): a 20 px icon, a
comfortable row height, space above and below each row, and the row whose
tool the open tab belongs to marked as selected. A disabled row keeps the
"coming soon" hover text.

**New Image.** From the Image row's context menu in the sidebar, the
dashboard's New Image tile, the Functions row's second button or the
palette: width, height and a background colour (or transparent) make a
blank PNG draft in the same folder, opened in a new tab.

## Addendum (2026-11-05): fal.ai, a hosted image provider with a model per purpose (FEAT-0099, ADR-031)

**The kind.** `hs_core::ai::Provider::Fal` is the second hosted image
kind beside 1min.AI and the first that only makes pictures: it has an
account and a key but no chat (`chats()` false, `self_hosted()` false,
`generates_images()` and `describes_images()` true). It is added from the
gallery's Image → Hosted Services card, and the Credentials table on
Settings → Security lists it like any provider.

**Models by purpose.** fal.ai is a catalogue of endpoints
(`fal-ai/flux/dev`, `fal-ai/nano-banana-pro/edit`,
`fal-ai/clarity-upscaler`, `fal-ai/florence-2-large/caption`…), not one
model with modes, so the provider carries one endpoint id per purpose
(`hs_core::ai_fal::FalModels`: generate, edit, enhance, upscale,
describe), edited in the provider form's **Models by Purpose** section.
**Test Connection** asks fal.ai whether it accepts the key without
running a model (the status of a request id that cannot exist: 401 for a
bad key, 404 for a good one). **Fetch Models** unlocks once that test
passed and reads the catalogue (`GET https://api.fal.ai/v1/models`,
`status=active`, `limit=100`, following `cursor` for up to three pages)
once per purpose - `category=text-to-image` for Generate,
`category=image-to-image` for Edit, the same category narrowed by the
search stems `restor`, `enhanc`, `denois`, `sharpen`, `deblur` and
`retouch` for Enhance (fal.ai has no enhancement category of its own),
by `upscal` and `resolution` for Upscale, and `category=vision` plus
`category=image-to-text` for Describe - and fills a picker beside each
field; an id can also be typed. Nothing is chosen by default: a fal.ai
call is billed, so the choice is the user's, and the Graphics form says
"No model chosen for this purpose" until it is made. The section also
shows the two numbers fal.ai's jobs read from the shared `ImageWorkflow`:
the Upscale **Ratio** and the Enhance **Refiner Strength**.

**The jobs.** Every call follows fal.ai's documentation as read on
2026-11-05: `Authorization: Key <FAL_KEY>`; the queue API on
`https://queue.fal.run` - `POST /{endpoint_id}` submits, then
`GET …/requests/{id}/status` is polled every second (`IN_QUEUE` with its
`queue_position`, `IN_PROGRESS`, `COMPLETED`), `GET …/requests/{id}` is
the output, `PUT …/requests/{id}/cancel` drops a queued request. The
status, result and cancel URLs come from the submit answer; when it has
none they are built from the endpoint's **owner and app only**
(`fal-ai/flux`, never `fal-ai/flux/dev`, which answers 405). A picture
goes in as `image_url` holding a base64 **data URI** (the documented
inline form; fal's CDN upload is only documented for its SDKs), which the
Graphics tab keeps small by sending its 1024 px attachment. The output's
`images[0].url` or `image.url` is downloaded at once, because fal's media
expires, and lands as a draft like every generated picture. Request
bodies send the common spellings together, since fal ignores the fields
a model lacks: **Generate** `prompt`, `image_size {width, height}`,
`aspect_ratio`, `num_images: 1`, `output_format: png`; **Edit**
`image_url` and a one-item `image_urls`, `prompt`, `strength`;
**Upscale** the ratio (`ImageWorkflow::upscale_ratio`, so a target size
becomes a multiple) as `upscale_factor` and `scale`; **Enhance** the same
family at a ratio of **1**, with the refiner strength as `creativity` and
its inverse as `resemblance`, so it never resizes (the owner's rule of
2026-10-23 holds here too); **Describe** - a fifth job the Graphics form
offers only for a fal.ai provider - `image_url` and, when typed, a
`prompt` for a model that answers a question, reading the text back from
`results`, `output`, `caption`, `text`, `description` or `answer` and
showing it under the form with a Copy button. Errors are read in fal's
shapes: `detail` as a string, a 422's `detail` array as `loc: msg`, or
`error`.

**Jobs, cancel and states.** A Graphics generation now runs as a
`hs_core::jobs` Job titled after its button (so it shows in the Jobs
panel) with a **Stop** button beside the spinner. A fal.ai job watches
the Job's cancel token (`ai_fal::Watch`): Stop ends the polling and
`PUT`s the cancel route, so a queued request is dropped on the server
and not only forgotten; the queue position and the running state are
reported as the Job's message. Any other provider's request is dropped
on Stop, which closes its connection. The form keeps its loading state
(spinner, Stop), error state (the toast where the button is, and the
Job's failure) and empty state (no provider, no model chosen for the
purpose).

**Tests.** `crates/hs-core/tests/ai_fal_mock.rs` drives the client
against a mock queue and catalogue (the shared server now lives in
`tests/common/mod.rs`): submit → two status polls → result → download,
the key on every queue call and on none of the media downloads, the
owner-and-app status route, the answer's own URLs when given, the data
URI, the Upscale ratio and the Enhance ratio of 1, a describing model's
text, Stop while queued (the cancel route is called and polling ends),
the per-purpose catalogue queries with the cursor followed and the ids
sorted, the key probe's 401 and 404, and the 422 error shape. Unit tests
in `ai_fal.rs` cover the request bodies, the output readers and the URL
rule; `tests/ai_fal_vault.rs` stores a key, saves the provider and reads
every file under the data folder to prove the key is nowhere in clear. A
live run against fal.ai with a real key remains the owner's check: no
key was available on the build machine (FEAT-0099).

## Dashboard (2026-10-29)

The activity's home tab wears the shape every activity now shares
(`hs_ui::dashboard::saved_dashboard`): a band with the activity's
mark, name and subtitle; the figures in equal rounded boxes;
**Start Here** with its first moves; **Functions** - the function list in its own card, with Start Here above it;
and the shared **Open Here** grid, each section ruled apart.

## Addendum (2026-11-06): clearing Recent (CR-0067)

Recent has **Clear Recent** and a per-entry remove, each confirmed; the stored list changes and the files themselves are never deleted.

## Addendum (2026-12-02): decoding and rendering leave the UI thread (BUG-0086)

- **Opening a picture of 256 KiB or more** reads and decodes it on the
  blocking pool, also when its tab is restored at startup or on a
  workspace switch; the tab says **Loading <name>…** until it is there,
  and one that cannot be decoded leaves its tab open with the reason in
  the pane. A smaller file - an icon, a screenshot - is decoded where it
  is asked for, as before: quick, and a file that is not a picture is
  still a toast with no tab.
- **The render** - the committed operations over the original, the
  Adjust sliders over that, and the copy to the texture's pixels - runs
  on the blocking pool, one at a time. A change made while one is
  running is rendered next, so the picture follows a dragged slider as
  fast as renders finish instead of holding the window for each.
- **What leaves the tab is the picture as it is now.** Save As, Make ICO
  and Convert to Icon render in place when a render is due or running,
  so a file is never saved one step behind the sliders.
- Not changed here: the diagram editor's per-frame hashing, validation
  and serialisation - see the addendum of 2026-12-05 (BUG-0097).

## Addendum (2026-12-05): saving leaves the UI thread (BUG-0099)

- **Save As and Make ICO** take what the picture is made of when the
  button is pressed (the last render, or the original with the
  operations and the sliders when a render is due or running), ask
  where it goes, and then render, encode and write on the blocking
  pool. The status bar says **Saving <name>…** and, when the file is
  on disk, where it went; the toast, the tab's path and the Recent
  entry follow then, not before. What is saved is still the picture as
  it was when the button was pressed.
- **The diagram's and the generator's exports** (PNG, SVG, PDF) copy
  the document and lay it out, draw it and write it the same way.
- **One file at a time per tab:** Save As, Make ICO or an export
  pressed while one is on its way to disk does nothing.
- Not changed: Convert to Icon renders in place (it opens a tab, it
  writes no file), and a diagram's own `.hdiag` save writes its small
  JSON in the frame.

## Addendum (2026-12-05): the diagram's document has a revision (BUG-0097)

- **The editor's document is a `Revised`**: the `DiagramDoc` and a
  number that moves with every change. It is read as before (`Deref`);
  there is no `DerefMut`, so it can be changed only through `edit()`
  (an action: add, delete, drag, align), `replace()` (Undo, Redo, Open,
  Import) and `settle()` - and each moves the number. A change that
  forgot to say so does not compile. The numbers come from one counter
  for the whole app, so a document put in another's place never repeats
  one.
- **The properties pane edits copies.** Its controls are drawn every
  frame and take `&mut` to what they show whether or not anything is
  typed, so each block - the title fields, the selected node, edge or
  frame, the fragments - is given a copy, and `settle()` writes the copy
  back only when it came back different.
- **Made once per change, by revision:** the laid-out scene, the count
  of validation errors under Status, the JSON of the Source view, and
  the draft file (still at most once a second while the diagram is
  dirty, still written in the frame). A frame with no edit compares one
  number for each; the fingerprint that streamed the whole document
  into a hasher on every frame is gone.
- Not changed: the Source view hands its text to egui's text widget on
  every frame, which hashes it for its own layout cache; the assistant's
  context is formatted every frame while its column is open; a drag
  moves the revision on every frame of the drag, as it changed the
  document on every frame before.

## Addendum (2026-12-11): a picture over the texture limit (BUG-0127)

- **A texture has a longest side** the graphics card takes
  (`max_texture_side`: 8192 with the limits egui asks wgpu for). A render
  with a side over it - a 9000 x 6000 photograph - was handed over whole
  and refused: a panic in a debug build, a fatal wgpu error in a release
  one, and again at every start while the tab was restored.
- **The texture is scaled, the picture is not.** `render` takes the
  limit (read from the frame's input when the render is started) and
  scales only the pixels it makes for the texture
  (`hs_ui::texfit::fit`), on the blocking pool with the rest of the
  render. The picture kept for editing, Save As, Make ICO and the
  assistant stays whole.
- **The canvas is laid out at the picture's own size**, not the
  texture's: Fit, the zoom figure, the crop rectangle and the
  transparent-colour picker count the picture's pixels, and the Size
  fields show its real width and height. Above the scale the texture
  was made at, zooming in shows the scaled pixels stretched.
- The same limit holds for every other picture the app draws; that is
  `hs_ui::texfit::FitLoader`, installed with the image loaders, and the
  fit in Analytics' panel picture.

## Addendum (2026-12-31): a diagram from Compose or a namespace (FEAT-0259)

An architecture diagram made from what is there, to edit after. It opens as a
new, unsaved diagram.

- **Where it starts:** Import → Compose File… in the diagram editor;
  **Draw Diagram** on a Compose project and beside the namespace picker of a
  cluster in Containers (Ctrl+Alt+D). Containers makes the document with
  `hs_diagram::stack` and hands it over as an `OpenRequest` with
  `GRAPHICS_MIME`; neither tool depends on the other.
- **Compose:** a box for each service with its image (or `build`) and its
  ports (`8080 → 80`), a frame for each network, an arrow for each
  `depends_on`. A service on several networks stands in the frame of the
  first and names the others (`+ back`). A project's files are read as
  `compose config` renders them, so several files and `extends` are merged,
  with every profile on. A file read on its own is drawn as it is: `${NAME:-8080}` as its default,
  `${NAME}` as `?`, and `include` and `extends` are not followed.
- **A namespace:** ingresses with their hosts, services with their ports, and
  Deployments, StatefulSets and DaemonSets with their images. An arrow goes
  from an ingress to the service of each path, and from a service to each
  workload its selector picks. Jobs and pods of no workload are not drawn.
  Kinds the account may not list are named in a toast.
- **Nothing else is read.** A value in `environment`, `command`, a label or a
  secret is never drawn. What `compose config` prints holds such values: it is
  parsed in memory and dropped, never logged or stored.
- A box takes its look from its image: databases, stores, queues, proxies.
  Those that need others stand above the ones they need.
- At most 200 boxes; how many were left out is said.
