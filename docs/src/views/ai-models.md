# The AI Models workspace

The **✨ AI Models** workspace (**Ctrl+4**, **⌘4** on a Mac) lists the AI models on this
computer: language models saved by **Ollama**, **LM Studio** and **Hugging Face**, and model files
saved anywhere else, such as Stable Diffusion or ComfyUI checkpoints. Models are often the largest
files on a disk, and the same model is easily downloaded twice by different apps.

## Where Filescape looks

Filescape looks for models as soon as the workspace opens. The panel on the left lists where it
looked:

| Where | What Filescape shows |
|---|---|
| Ollama (`~/.ollama/models`, the folder `OLLAMA_MODELS` points to, and on Linux `/usr/share/ollama/.ollama/models`) | Each installed model by its Ollama name, such as `llama3.2:3b`, with its vision add-on if it has one. Ollama names its files by checksum; Filescape reads Ollama's own list to name them. |
| LM Studio (`~/.lmstudio/models`, or the older `~/.cache/lm-studio/models`) | Each model file. |
| Hugging Face (`~/.cache/huggingface/hub`, or the folder `HF_HUB_CACHE` or `HF_HOME` points to) | Each downloaded model by its Hugging Face name, such as `google/gemma-3-1b-it`. A repository with several GGUF versions shows each one. |
| Downloads | Model files you downloaded by hand. |
| Filescape | The models [Ask AI](ask-ai.md) downloads with **Get a model…**. |
| Folders you add | Press **✚ Add folder…** to also look in a folder of your choice. Press **✖** beside it to stop. |
| The Storage Analysis scan | If you've scanned a drive or folder in Storage Analysis, its model files are included without scanning again. |

Outside the Ollama, LM Studio and Hugging Face folders, a file counts as a model when it is 16 MB or
more and has a model extension: `.gguf`, `.safetensors`, `.ckpt`, `.pt`, `.pth`, `.onnx`,
`.mlmodel` and the others in the [AI models category](../filtering/categories.md), or is named
`pytorch_model*.bin` or `model*.bin`.

Filescape only reads the first few kilobytes of each model file, where the model describes itself,
so looking is quick. **⟳ Look again** looks once more, for example after downloading a model.
**Cancel** stops it.

Files that belong to one model are shown as one entry: numbered parts
(`model-00001-of-00004.safetensors`), all the generic files of one folder (`model.safetensors`,
`pytorch_model.bin`), and the parts of an Ollama model.

## Reading the list

A strip above the list adds things up:

| Total | Meaning |
|---|---|
| **Models** | Models found, not counting Ollama downloads no model uses. |
| **On disk** | Space the model files take on the drive. A file shared under two names (a hard link) is counted once, so this can be less than the sizes in the list added up. |
| **Recoverable** | Space in unused Ollama downloads. **Free up space** opens Storage, which also finds unfinished downloads and old versions. Extra copies are marked in the list but not counted, since Filescape doesn't remove them. |
| **Locations** | Folders models were found in. |
| **Runs in Filescape** | Whole GGUF models on this computer, which Ask AI and the Lab can load. |

Each model has a coloured tile for its kind: **Language**, **Image generation**, **Video
generation**, **Audio and speech**, **Embedding**, **Vision**, **Multimodal**, **Adapter or LoRA**,
or **Unidentified**. The kind comes from the model's own files when they say: the architecture in a
GGUF file, or the class named in a Hugging Face `config.json` or `model_index.json`. Otherwise it's
a guess from the folder it's in (ComfyUI's `loras` or `checkpoints`, say) or its name: a guess has
a dashed tile and says **(probably)**. When nothing tells, the model is **Unidentified** rather than
assumed to be anything.

The second line gives the details:

`Language  ·  GGUF · qwen3 · 1.7B · Q4_K_M · 40K context`

| Detail | Meaning |
|---|---|
| Format | **GGUF** (used by Ollama, LM Studio and llama.cpp), **safetensors**, **PyTorch**, **ONNX** or **Core ML**. |
| Family | The model's architecture, such as llama, qwen3 or gemma3, from a GGUF file. |
| Parameters | The number of parameters, such as 8B (8 billion). Larger models know more and need more memory. |
| Precision | How the numbers in the model are stored. **F16**, **BF16** and **F32** are full precision; names like **Q4_K_M** or **Q8_0** are smaller, compressed (quantized) versions. Safetensors models compressed by another tool show the method from their `config.json`, such as **GPTQ 4-bit**, **AWQ 4-bit**, **MLX 4-bit**, **EXL2 4.65-bit** or **BitNet 1.58-bit**. |
| Context | The longest text the model can read at once, in tokens (roughly ¾ of a word each). |
| Add-on | A vision projector or adapter that works together with a model, not on its own. |

A green dot beside the app means Filescape can run the model; an orange dot on the tile means it's
an extra copy or an unused download.

### Finding a model

- The chips above the list (**All**, **Language**, **Image** …) show one kind of model. Only kinds
  that were found get a chip.
- **Search models** matches names, details, apps and paths. Every word must match.
- **Sort** orders by size, name, type or app.
- **Filters** shows only models from one app, in one format, that run in Filescape, that **fit this
  computer**, or that are copies and unused downloads. **Fits this computer** is a quick estimate
  from the file size: the model, with room for a short conversation, fits the memory Filescape can
  give it. **Will it run?** on the model's page has the details.
- The two buttons beside Sort show every model file on its own line, or **versions of one model
  together**: `qwen3:1.7b` from Ollama and `Qwen3-1.7B-Q8_0.gguf` from LM Studio sit under one
  heading with their precisions and apps. Click a heading to open it. Versions are put together by
  name, never treated as copies: copies are found only by comparing the files' contents.

The **Locations** panel on the left lists where Filescape looked, with how many models and how much
space it found in each. Click a folder to open it in Files. The ⟨ button folds the panel away, and
the ⟩ button on the thin rail brings it back.

### The model panel

Click a model to see it on the right: its kind, its parameters, size, precision and context (or
**Unknown** when the files don't say), whether Filescape can run it and why not, its files, and
other places the same files are kept. Every action for the model is here, and in its **⋯** menu or
right-click menu. Only actions that apply to it are shown:

| Action | What it does |
|---|---|
| **Inspect** | Opens the model's page, below. Double-clicking a model does the same. |
| **Ask AI** | Opens [Ask AI](ask-ai.md) with the model picked. |
| **Open in Lab** | Opens [the Lab](model-lab.md) with the model picked. |
| **Will it run?** | Opens the model's page at **Will it run?** |
| **Compare…** | Opens the model's page compared with another model you choose. |
| **Show in Files** | Opens the folder it's in, with the file selected. |
| **Show in Storage Analysis** | Selects it on the map when the current scan includes it; otherwise scans the folder it was found in. |
| **Copy path** | Copies the path of its first file (menu only). |
| **Optimise size…** | Makes a smaller copy at a lower precision: see [Shrinking a model](#shrinking-a-model). Professional. |
| **Get a ready-made build…** | For a chat model in a format Filescape can't run or shrink (GPTQ, AWQ, EXL2, MLX, LittleBit and other safetensors): opens [Get a model](ask-ai.md#getting-a-model) in Ask AI, with the same model picked when Filescape offers it. The model you have stays as it is. |
| **Move to Trash…** | Removes the model after showing everything it removes. **Move to Recycle Bin…** on Windows. |

## Inspecting a model

Double-click a model, or press **Inspect**, to see what's inside it. Filescape reads only the
part of each file where the model describes itself and lists its pieces, never the weights, so
this takes a moment even for a model of many gigabytes. The **←** button or **Esc** goes back to the
list.

The top of the page shows the model's kind, name, format and app, with **Ask AI**, **Open in Lab**,
**Show in Files** (the folder button) and **Compare…** beside it. Below, tiles give the facts most
people want first: parameters, size, precision, context, layers and whether Filescape can run it.
A fact the model's files don't give says **Unknown**. Hover over a fact's name for a short
explanation of the term.

The tabs on the left (**Overview**, **Health**, **Will it run?**, **Structure**) are for everyone.
The ones under **Advanced** (**Tensors**, **Tokens**, **Metadata**) show the model's raw parts.

At the top of **Overview**, **What Filescape can do** shows six steps: **Identified**,
**Inspected**, **Memory estimated**, **Benchmarked**, **Can convert** and **Runs in Filescape**.
A step is green only when Filescape has done it for this model; hover over one to see why it
isn't. Recognising a format doesn't mean Filescape can run it: Filescape runs GGUF models, and a
GPTQ, AWQ, EXL2, MLX or LittleBit model is listed, inspected and explained, but needs its own
software to run.

**Overview** lists what's known about the model in groups (about it, how it's compressed, its
shape, how it handles text, and the file), such as its architecture, layers, attention heads, context length,
vocabulary, licence and number of parameters. A tag beside each fact says where it comes from:

| Tag | Meaning |
|---|---|
| **file** | Read from the model file itself. |
| **calculated** | Worked out by Filescape from the model file, for example the number of parameters, by adding up its tensors. |
| **publisher** | Stated in the publisher's files beside the model (`config.json` or the README of a Hugging Face download). Filescape hasn't checked it against the weights. |

The **Compression** group says how small the weights are stored (from full precision down to
ternary, 1.58 bits, and research methods under 1 bit), the average **bits per weight**, any
low-rank factor pairs found in the shapes, and what software runs a model stored this way.
Compressed safetensors pack several weights into each stored number, so Filescape unpacks them to
count the parameters; where it can't (EXL2, LittleBit), it says so rather than showing a wrong
number. **Commercial use** reads the licence name: **Allowed** for licences such as Apache 2.0 or
MIT, **Allowed, with conditions** for licences such as Llama's or Gemma's, **Not allowed** for
non-commercial licences such as CC BY-NC, and **Unknown** for anything else. Read the licence
itself before relying on it.

**Where it came from** shows the model it was made from and any changes its files declare:
fine-tuned, merged, LoRA adapter, quantised, distilled, pruned, converted, or refusals changed
(models described as "abliterated" or "uncensored"). Each line has a tag for where the claim
comes from, strongest first:

| Tag | Meaning |
|---|---|
| **Filescape** | Filescape made this change itself and recorded it in a `.lineage.json` file beside the model. |
| **file** | Written in the model file's metadata by whoever made it, such as GGUF's base model entries. |
| **publisher** | Stated in the publisher's files beside the model: the README's `base_model` and `tags`, `adapter_config.json` or `mergekit_config.yml`. |
| **name only** | Only suggested by the model's name. Names are often wrong, so this is a guess. |

None of these are checked against the weights, and a name never counts as proof. When Filescape
made the model, **Modification history** lists every step from the original, with the settings
and measured results. Notes below explain licence rules that pass on to models made from this
one, such as Llama's and Gemma's terms or a non-commercial licence, and warn when a model's
refusals have been changed, since it may answer requests the original would decline.

**Compression & Efficiency** puts the compression facts side by side. Bars show how big the
weights would be at 16, 8, 4 and 2 bits, worked out from the parameter count, with **This file**
placed among them at its real size. A 4-bit file is usually a little bigger than the 4-bit bar,
because real formats keep scales beside the weights and some layers at higher precision. For chat
models of a billion parameters or more, a dimmed **LittleBit · Research reference** row shows the
size the LittleBit paper's method would reach at 0.1 bits per weight. It is a research result
only: Filescape can't make or run such a model, its code is for non-commercial use, and quality
drops a lot at that size.

Below the bars, the card lists the method, bits per weight, size on disk, the memory needed here
(an estimate, compared with what this computer can give a model), the software that runs it,
commercial use, and the Lab's measured speed when there is one. **Quality** always says **Not
measured**: how small a model is stored doesn't tell how well it answers, so compare models in
the Lab. **Other versions on this computer** lists other copies of the same model at different
precisions, with **Open** to inspect one. When Filescape can't run the model, or it needs more
memory than this computer has, **Ready-made builds Filescape can download** lists up to two
models from [Get a model](ask-ai.md#getting-a-model) that fit here, the same model first when
Filescape has it. **Get…** shows its details in Ask AI before anything is downloaded, and nothing
on your computer is removed or replaced. Click the card's title to fold it away.

Below, **How the numbers are stored** shows how much of the model is kept in each number type. A
**Q4_K_M** model, for example, keeps most of its numbers as Q4_K and a few important ones at the
higher Q6_K precision.

**Health** checks the model and lists what it found, problems first:

- whether every part of a model split into several files is there;
- whether a file is cut short, as a stopped download leaves it, or damaged, with tensors that
  overlap or are out of place;
- whether the format is safe to open (GGUF and safetensors) or can contain code (PyTorch
  checkpoints);
- whether the number of parameters matches the model's size label, and whether a GGUF model has a
  vocabulary and a chat template.

These checks only use what was already read, so they're instant. Ollama and Hugging Face name each
downloaded file by its SHA-256 checksum. For those, **Verify checksum** reads the whole model and
compares, which proves not a single byte has changed since it was downloaded. It takes a while for
a large model; **Cancel** stops it.

**Check the numbers** reads a small sample of every tensor (about 128 KB of each) and looks for
broken values (NaN or infinite, which make a model give wrong answers) and tensors that are all
zeros, which usually means their data was damaged or left out. Click a tensor it lists to see it
in **Tensors**.

**Will it run?** estimates how much memory the model needs on this computer, and where it would
run:

- **This computer** shows the processor (its name, how many threads it runs at once, and the
  instruction sets Filescape's AI runtime uses), the memory and how much is free now, and the
  graphics card with its memory. On a Mac with Apple silicon the memory is shared with the
  graphics chip. If Filescape can't find the graphics card's memory, type it in. **Filescape runs
  models on** says where Filescape's own Ask AI and Lab run models, as its runtime reports it: the
  graphics chip on a Mac with Apple silicon, the graphics card on Windows and Linux when its
  drivers support Vulkan, and otherwise the processor. Graphics built into the processor (Intel
  or AMD integrated graphics) have no memory of their own, so Filescape says how much of main
  memory they can use and never counts the same memory twice. **Memory speed** comes from copying
  memory for a moment; on the processor, how fast a model writes depends mostly on it.
- Move **Context** to choose how much text the model reads at once, in tokens (about ¾ of a word
  each). The memory a model needs grows with it, because it keeps a cache of everything it has
  read. **Compact (Q8)** stores that cache in about half the space.
- **In Filescape** says whether Ask AI and the Lab can run it here, and where. If it needs more
  memory than is free right now, it says so: close other apps first.
- Where Filescape runs models on the processor (an Intel Mac, or a PC without Vulkan), **In apps
  that use the graphics card** says the same for Ollama, LM Studio and other apps that put models
  on a graphics card: fully on the card (fast), split between the card and main memory, on the
  processor, or not at all. Where Filescape uses the graphics chip or card too, there is one
  answer.
- If the Lab's **Speed** tab has measured the model on this computer, its newest result is shown,
  with the context, the processor or graphics chip and the threads it ran with. If it hasn't,
  **Estimate, not measured** gives a range of how fast it would write: scaled from another model
  the Lab measured here, or else from the memory speed. On a graphics chip there's no estimate
  until something has been measured.
- When Filescape can't run the model, or it's too big for this computer, **On this computer
  instead** lists up to three models you already have that Filescape can run and that fit, the
  same family first. **Open** goes to that model's **Will it run?**. Fitting in memory says nothing
  about how well a model answers. Below it, **Ready-made builds Filescape can download** lists
  models from [Get a model](ask-ai.md#getting-a-model) that would fit; **Get…** shows one's details
  in Ask AI first.
- The bar shows the model itself, the cache and working space, against the memory available.
- **At other context lengths** lists the same for each length, and **Smaller versions of this
  model** what a compressed version would need, such as Q4_K_M.

These are estimates in the way llama.cpp lays a model out, which Filescape, Ollama and LM Studio
all use. Each app adds a little of its own, and the system and other open apps need memory too.

**Structure** shows how the model is built and where its space goes:

- The strip at the top shows the model's layers in order, left to right. A taller column takes
  more space, which shows at a glance which layers were kept at a higher precision.
- Below, the model is drawn as a map, like the [treemap](treemap.md) of a drive: each box is a
  layer, the embeddings or the output, sized by the space it takes and divided into its tensors.
  Click a box, or a column of the strip, to see that layer on its own, with each tensor named.
  **⏴ Whole model**, or a right-click on the map, goes back. Click a tensor to find it in the
  Tensors list.
- **Colour by** switches between **What it does** (embeddings, attention, feed-forward,
  mixture-of-experts, normalisation and output) and **Number type** (such as Q4_K or Q6_K).
  Rest the pointer on a colour in the key to see what it means.

**Tensors** lists every tensor (block of numbers) in the model with its type, shape, number of
values and size. Type in the box to show only some, such as `attn` for the attention tensors or
`Q6_K` for one type. Click a column heading to sort by it, and again to reverse. Right-click a
tensor to copy its name.

Click a tensor to see more about it on the right, with its numbers: their average, spread,
smallest and largest, how many are zero, and a histogram of their values. For a large tensor
Filescape reads a sample from across it, which takes a moment. It reads full and half precision
(F32, F16, BF16) and the common compressed types (Q4_0, Q4_1, Q5_0, Q5_1, Q8_0, Q4_K, Q5_K and
Q6_K); for other types only the facts are shown.

**Tokens** shows the model's vocabulary: the pieces of text, called tokens, that it reads and
writes. Filescape reads it from a GGUF file, or from `tokenizer.json` beside a Hugging Face model.

- The summary gives the number of tokens, the kind of tokenizer, how many tokens start a new word,
  and the special tokens that mark the start and end of text and of each turn in a conversation.
- **What the tokens are** sorts every token by its first letter: Latin, Chinese and Japanese,
  Cyrillic, Arabic and so on, numbers, punctuation and indentation. It's a quick guide to which
  languages a model handles well, since a language with few tokens takes many more of them to
  write, which is slower and fills the context sooner. Click a line to list only those tokens.
- **How long the tokens are** is a histogram of their lengths in characters, and **Longest**
  shows the longest ones.
- **Chat template** shows how a conversation is laid out for the model, and says which format it
  uses (such as ChatML or Llama 3) and whether it mentions tool calls, a thinking mode or images.
- On the right, every token is listed with its number. A space is shown as `·`, a new line as `↵`
  and a tab as `⇥`. Type in the box to find tokens, or `#` and a number to find one by its number.
  Right-click a token to copy it. Letters the app's fonts can't show, such as Chinese, are shown
  by their code points (`U+4E2D`); copy the token to see it elsewhere.

Some tokens are only part of a character: a Chinese character or an emoji takes several bytes,
and a model joins these pieces to spell anything its vocabulary lacks.

**Metadata** lists every entry the model file carries, such as its training settings and
tokenizer, with a box to find one.

**Compare…**, at the top right, puts this model beside another one from the list, in a
**Compare** tab:

- A sentence sums up what they share, for example "Same architecture and size, stored at
  different precisions" for two downloads of one model compressed two ways, or "The same kind of
  model at a different size".
- Their facts side by side, with the ones that differ highlighted.
- **Where the space goes**: the embeddings, attention, feed-forward and other parts of each.
- **How the numbers are stored** in each, by number type.
- **Metadata that differs**, entry by entry.
- **Tensors**, matched by name, showing those stored differently (another number type or shape)
  and those only one of them has. A Hugging Face model's tensor names are translated to GGUF's, so
  a GGUF download can be compared with the original it was made from.

Only what the files say about themselves is compared, not the weights. **Stop comparing** closes
the tab.

GGUF and safetensors models can be inspected. PyTorch checkpoints (`.ckpt`, `.pt`, `.pth` and
`.bin`) are never opened, because they are saved with Python's pickle, which can run code when a
file is opened. Their names and sizes are shown, and the same model in safetensors or GGUF format
can be inspected instead. Files only in the cloud aren't read, so as not to download them.

## Copies and unused downloads

The heading says how much space is used by **extra copies** and by **Ollama downloads no model
uses**.

- **copy** marks a model whose files are byte-for-byte the same as a model higher in the list,
  for example the same GGUF file in LM Studio and in Downloads. **has copies** marks the first
  one. The details on the right list where the other copies are. Copies are confirmed by reading
  the files, as the [Duplicates](../analysis/duplicates.md#how-detection-works) tab does, but only
  files of exactly the same size are read.
- **not used by any Ollama model** marks an Ollama file that none of Ollama's installed models
  needs, usually left behind by a removed model or a stopped download.

Filescape doesn't delete anything by itself. To free space, use [Storage](#freeing-space), or
right-click a model and choose **Move to Trash…** (see [Removing a model](#removing-a-model)).

Files that are only in the cloud are listed but not read, so their details are missing and they
aren't checked for copies. Reading them would download them.

## Freeing space

Press **🖴 Storage** in the toolbar to see how much space models take. The strip at the top shows
**On disk** (files shared as one are counted once), **Can be freed** and how many **Apps** keep
models; below it is the space by app (Ollama, LM Studio, Hugging Face and other folders), and what
can be freed:

- **Downloads no model uses**: Ollama files none of its models needs, usually left behind by a
  removed model or a stopped download.
- **Unfinished downloads**: Ollama, Hugging Face and browser downloads of model files that stopped
  part way (such as `model.gguf.crdownload`). Anything written to in the last ten minutes may
  still be downloading, so it's left out.
- **Older Hugging Face versions**: Hugging Face keeps every version of a model a program
  downloaded. Programs use the current one (the one its `refs` point to); the older ones, and
  files no version uses, can go.

Under them, folded away, **Extra copies, for information** lists model files that are
byte-for-byte the same as files another model keeps, such as the same GGUF file in LM Studio and
in Downloads, or the same model inside two apps. They're listed only: Filescape doesn't remove
them or share them as one file, because an app or editor extension may load either copy from
where it is, and an update to it may rewrite its copy in place. **Inside** names the app,
extension or program whose own files a copy is in, and **Details** shows where the other copy is.
They aren't counted in **Can be freed**.

Each item is marked **Safe to remove** or **Probably unused**, and **Why** lists what that rests
on (hover over the mark to see the same list):

- **Safe to remove**: the app's own records say nothing uses it, such as a file none of the models
  in Ollama's list names, or a download that stopped more than a day ago.
- **Probably unused**: nothing Filescape can see uses it, but something it can't see might. An
  older Hugging Face version is one: programs normally ask for the current version, but one that
  asks for an exact older version by its code still uses it. A download that stopped less than a
  day ago is another, since a paused download could carry on from it.

Filescape also looks at what the models it found link to. If a model elsewhere is a link to a file
here (some tools link Ollama's downloads into LM Studio's folder, for example), that file is kept
and the item says which model links to it; if nothing else is left, the item isn't offered.

**Move to Trash…** shows every file, folder and link it removes, and
asks once. Choose **Move to Trash** to be able to put it back (the space comes back when the Trash
is emptied), or **Delete for good** to get the space back straight away. Removing one item at a
time is free; ticking several and pressing **Remove N items…** is part of managing models in bulk,
in Filescape Professional.

After a removal the page stays where it was: a note at the top says what was freed and what can
still be freed below, and a section the removal emptied keeps a line saying **cleared** while
Filescape looks again.

Filescape only calls something unused when the app's own records say so. If Ollama's list of
models or Hugging Face's version records can't be read, nothing in that folder is offered.

## Removing a model

Right-click a model in the list and choose **Move to Trash…**. Filescape shows everything that
goes before anything happens:

- **Ollama**: the model's entries in Ollama's list, and the files only it uses, as `ollama rm`
  would. Files other models share are kept.
- **Hugging Face**: its files in the cache, and the links to them in each version.
- **LM Studio and other folders**: its files.

If Ollama is downloading a model, let it finish first. If another model links to the files (a
tool can link an Ollama download into LM Studio's folder, for example), Filescape doesn't remove
it and says which link would stop working. A model inside an app, an editor extension or another
program's own folder isn't removed either, since that program may load it from there.

## Moving models to another drive

**Storage** lists where Ollama, LM Studio and Hugging Face keep their models. **Move to another
drive…** moves one app's whole folder to a folder you choose on another drive, and leaves a link
where it was, so the app finds its models as before without any setting changing. This is part of
managing models in bulk (Professional).

Filescape checks first that the other drive has room and that Ollama isn't running (quit
LM Studio, or programs using Hugging Face models, yourself). Then it copies everything into a new
folder named, say, `Ollama models`, compares the copy with the original, and puts the link in
place. The original is deleted only after the link has been checked; if anything fails or you
press **Stop**, everything is put back as it was. On Windows the link is a directory junction,
which needs no special rights.

A folder that has already been moved shows where its link leads, and **Move back…** undoes the
move: Filescape checks that this drive has room (and that Ollama isn't running), copies the models
back beside the link, compares the copy, and puts it in place of the link. The folder on the other
drive is deleted only after that; if anything fails or you press **Stop**, the link stays as it
was and the app keeps finding its models on the other drive. Moving back is Professional, like
moving.

## Shrinking a model

Right-click a GGUF model in the list and choose **Optimise size (quantise)…** to open **Optimise
model size**, which makes a smaller copy with
less precise weights: it loads faster, needs less memory, and writes slightly worse. This is part
of model quantisation (Professional).

Pick a size, from **Q8_0** (barely different from the original) to **Q2_K** (smallest, for trying
out only); each shows roughly how big the new file will be, and sizes that wouldn't be smaller are
greyed out. **Q4_K_M** is the usual choice. The new file goes beside the original, or, for a model
in Ollama's or Hugging Face's own folder, in Filescape's models folder; choose another with
**Choose…**.

The original is only ever read. The new file is written under a temporary name and named only once
it's finished, so stopping or a failure leaves nothing half-written behind. Shrinking an
already-shrunk model is allowed with a warning: it loses more than shrinking the original would.
llama.cpp does the work in a separate copy of Filescape, so a model it can't handle can't take the
app down with it.

Before it starts, the window checks the computer: whether the drive has room for the new file
(it won't start without it, and warns when the drive would be nearly full afterwards), and how much
memory shrinking needs at once against what's free now. That figure comes from the model's largest
tensor, because llama.cpp works on one tensor at a time and reads the original straight from disk.
Short memory only warns: the computer may slow down, but the result is the same.

While it runs, Filescape keeps a note of the job, so if Filescape quits or the computer restarts
half way, the Lab's [Workshop](model-lab.md#the-model-workshop) page lists it with **Discard**
(removes the unfinished file) and **Start again**.

Before the new file is named, Filescape reopens it and checks it: it must read as a model, say the
precision you chose, hold every part (tensor) of the original with the same shape, and be long
enough for all of them. If any check fails, the new file isn't kept and the window says which.

When it passes, the window shows the original and the new file side by side: size on disk,
precision, bits per weight (the file's size in bits over its weights, measured from the files),
the number of weights and of tensors, and how many tensors now use fewer bits (some, such as
normalisation weights, stay precise on purpose). **Compare with the original** opens both in the
model's page to compare every tensor; **Show in Files** shows the new file. The checks say the file
is complete and well formed, not how well it writes: try it in Ask AI or on the Lab's **Compare**
page for that.

Filescape also writes the new file's history beside it, as `name.gguf.lineage.json`: that it was
shrunk, from which model, to which size, and the sizes and bits per weight before and after. The
new model's page shows it under **Where it came from**, and a copy made from that copy keeps the
earlier steps too.

## On the command line

`filescape --cli --models PATH` prints the models in a folder without opening a window. See
[Command line](../reference/command-line.md).
