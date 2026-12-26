"""Assemble and verify a Global Traditional Chinese (zh-TW) Windows portable release."""

from __future__ import annotations

import argparse
from datetime import datetime, timezone
import hashlib
import io
import json
from pathlib import Path
import struct
import subprocess
import time
import tomllib
import urllib.request
from zipfile import ZIP_DEFLATED, ZipFile

ROOT = Path(__file__).resolve().parents[1]

UPSTREAM_KIT_URL = (
    "https://github.com/sspture/sugar-desktop/releases/download/"
    "v0.2.20/Sugar-v0.2.20-win-x64.zip"
)
UPSTREAM_KIT_FILENAME = "Sugar-v0.2.20-win-x64.zip"
UPSTREAM_KIT_SHA256 = (
    "57d0722389d0776b020d952a7ab2ecd507ffa2d3f83875e7bbce35af022d881b"
)
UPSTREAM_PREFIX = "友纪战力巡查终端/"

PACKAGE_DIR = "友纪战力巡查终端-繁中版"
EXE_NAME = "sugar-desktop-tw.exe"
LAUNCHER_NAME = "启动-繁中版.cmd"
TW_README_NAME = "使用说明-繁中版.txt"
UPSTREAM_NOTES_NAME = "版本更新说明.txt"
RUNTIME_REL = "resources/runtime-data.zip"

REQUIRED_RUNTIME_FILES = frozenset(
    """
    mask_effects.json controls.json entry_data.json model_data.json object_data.json
    pause.png play.png reference.json route_private.json scene_data.json scene_private.json
    settings-import.json settings-moon.webp settings-companions.webp settings-orbit.webp
    destiny_opening.json controls.html controls-app-icon.png
    stop.png settings.png equipment_icons.json desire_data.json event_catalog.json
    settings.html target_names_tw.json
    """.split()
)

LAUNCHER_CONTENT = (
    "@echo off\r\n"
    "setlocal\r\n"
    'set "SUGAR_DESKTOP_DATA=%~dp0data"\r\n'
    'start "" "%~dp0sugar-desktop-tw.exe"\r\n'
)

TW_README_TEMPLATE = """友纪战力巡查终端 · 国际服繁中版 ({tag})

使用前准备：
1. 模拟器推荐使用 MuMu（支持 1280x720 与 1920x1080 横屏，驱动会自动按基准分辨率缩放截图与触控坐标）。
2. 游戏安装国际服包名 com.smilegate.chaoszero.stove.google，并将游戏内语言设为「繁體中文」。
3. 推荐双击「启动-繁中版.cmd」启动：数据与设置会自动隔离保存在本目录下的 data\\，不会与国服版 %LOCALAPPDATA% 中的旧配置冲突。

本发布包已内置：
- {exe_name}（含国际服繁中 UI/OCR 识别规则、S5/S6 银河系灾害卡厄思连刷与常规出击全流程适配）
- resources/runtime-data.zip（双服资源 + 国际服繁中 S6 文本投影库与装备路线档案）
- models/ppocr/（上游 PP-OCRv5 18,383 字符模型 + DirectML 加速库，完整覆盖繁中游戏字库）

源码与问题反馈：
https://github.com/boitar/sugar-desktop
"""


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def require(condition: bool, message: str) -> None:
    if not condition:
        raise ValueError(message)


def git(*args: str) -> str:
    return subprocess.check_output(["git", *args], cwd=ROOT, text=True).strip()


def download_bytes(url: str, *, retries: int = 3, timeout: int = 180) -> bytes:
    last_err: Exception | None = None
    for attempt in range(1, retries + 1):
        try:
            print(f"Downloading ({attempt}/{retries}): {url}", flush=True)
            req = urllib.request.Request(
                url,
                headers={"User-Agent": "sugar-desktop-tw-release/1.0"},
            )
            with urllib.request.urlopen(req, timeout=timeout) as resp:
                return resp.read()
        except Exception as exc:  # noqa: BLE001
            last_err = exc
            if attempt < retries:
                wait = attempt * 3
                print(f"  download failed ({exc}); retrying in {wait}s...", flush=True)
                time.sleep(wait)
    raise RuntimeError(f"Failed to download {url}: {last_err}")


def cached_download(
    cache_dir: Path,
    filename: str,
    url: str,
    expected_sha256: str,
    *,
    expected_bytes: int | None = None,
) -> bytes:
    cache_dir.mkdir(parents=True, exist_ok=True)
    cached_path = cache_dir / filename
    if cached_path.is_file():
        data = cached_path.read_bytes()
        if sha256_bytes(data) == expected_sha256:
            if expected_bytes is None or len(data) == expected_bytes:
                print(f"OK (cached): {filename} ({len(data):,d} bytes)", flush=True)
                return data
        print(f"Cache mismatch for {filename}; re-downloading...", flush=True)

    data = download_bytes(url)
    actual_sha = sha256_bytes(data)
    require(
        actual_sha == expected_sha256,
        f"SHA-256 mismatch for {filename}: expected {expected_sha256}, got {actual_sha}",
    )
    if expected_bytes is not None:
        require(
            len(data) == expected_bytes,
            f"Size mismatch for {filename}: expected {expected_bytes}, got {len(data)}",
        )
    cached_path.write_bytes(data)
    print(f"OK (downloaded): {filename} ({len(data):,d} bytes)", flush=True)
    return data


def parse_character_dict(yaml_text: str, expected_symbols: int, expected_sha256: str) -> bytes:
    """Extract PostProcess.character_dict from PaddleOCR inference.yml and verify SHA-256."""
    for unescape_quotes in (False, True):
        chars: list[str] = []
        in_dict = False
        for line in yaml_text.splitlines():
            if "character_dict:" in line:
                in_dict = True
                continue
            if in_dict:
                if line.startswith("  - ") or line.startswith("- "):
                    val = line.split("- ", 1)[1]
                    if unescape_quotes:
                        if len(val) >= 2 and val[0] == "'" and val[-1] == "'":
                            val = val[1:-1].replace("''", "'")
                        elif len(val) >= 2 and val[0] == '"' and val[-1] == '"':
                            val = json.loads(val)
                    else:
                        if len(val) >= 2 and val[0] == val[-1] and val[0] in ("'", '"'):
                            val = val[1:-1]
                    chars.append(val)
                elif line and not line[0].isspace():
                    break
        if len(chars) != expected_symbols:
            continue
        dict_bytes = ("\n".join(chars) + "\n").encode("utf-8")
        if sha256_bytes(dict_bytes) == expected_sha256:
            return dict_bytes
    raise ValueError(
        f"Failed to extract {expected_symbols}-symbol dictionary matching SHA-256 {expected_sha256}"
    )


def verify_pe_exe(exe_bytes: bytes, expected_commit: str | None) -> None:
    require(len(exe_bytes) > 0x40, "EXE file is truncated")
    offset = struct.unpack_from("<I", exe_bytes, 60)[0]
    require(
        exe_bytes[offset : offset + 6] == b"PE\0\0\x64\x86",
        "EXE is not a valid Windows x86_64 PE binary",
    )
    if expected_commit:
        require(
            expected_commit.encode("ascii") in exe_bytes,
            f"EXE does not embed expected git commit {expected_commit}",
        )


def verify_runtime_zip(runtime_bytes: bytes) -> None:
    with ZipFile(io.BytesIO(runtime_bytes)) as archive:
        require(archive.testzip() is None, "TW runtime-data.zip CRC check failed")
        names = archive.namelist()
        require(len(names) == len(set(names)), "TW runtime-data.zip contains duplicate entries")
        missing = REQUIRED_RUNTIME_FILES - set(names)
        require(not missing, f"TW runtime-data.zip missing required files: {sorted(missing)}")
        tw_names = json.loads(archive.read("target_names_tw.json").decode("utf-8"))
        require(bool(tw_names), "target_names_tw.json inside runtime-data.zip is empty")


def verify_package_zip(package_bytes: bytes, expected_files: dict[str, bytes]) -> None:
    prefix = PACKAGE_DIR + "/"
    with ZipFile(io.BytesIO(package_bytes)) as archive:
        require(archive.testzip() is None, "Generated release ZIP failed CRC check")
        names = archive.namelist()
        expected_names = {prefix + rel for rel in expected_files}
        require(
            len(names) == len(expected_files) and set(names) == expected_names,
            "Generated release ZIP entries do not match expected manifest",
        )
        verify_runtime_zip(archive.read(prefix + RUNTIME_REL))
        for rel, content in expected_files.items():
            require(
                archive.read(prefix + rel) == content,
                f"Generated release ZIP member mismatch: {rel}",
            )


def load_upstream_kit(cache_dir: Path, upstream_kit_path: Path | None) -> dict[str, bytes]:
    if upstream_kit_path is not None:
        raw = upstream_kit_path.read_bytes()
        actual = sha256_bytes(raw)
        require(
            actual == UPSTREAM_KIT_SHA256,
            f"Upstream kit SHA-256 mismatch ({upstream_kit_path}): expected {UPSTREAM_KIT_SHA256}, got {actual}",
        )
        print(f"OK (local kit): {upstream_kit_path} ({len(raw):,d} bytes)", flush=True)
    else:
        raw = cached_download(
            cache_dir,
            UPSTREAM_KIT_FILENAME,
            UPSTREAM_KIT_URL,
            UPSTREAM_KIT_SHA256,
        )
    with ZipFile(io.BytesIO(raw)) as archive:
        require(archive.testzip() is None, "Upstream kit ZIP is corrupted")
        return {
            name.removeprefix(UPSTREAM_PREFIX): archive.read(name)
            for name in archive.namelist()
            if name.startswith(UPSTREAM_PREFIX) and not name.endswith("/")
        }


def collect_ocr_models(
    spec: dict,
    upstream_files: dict[str, bytes],
    cache_dir: Path,
) -> dict[str, bytes]:
    models: dict[str, bytes] = {}

    # 1. Detector (det.onnx): prefer upstream kit if SHA matches, else HuggingFace
    det_spec = spec["detector"]
    det_rel = f"models/ppocr/{det_spec['filename']}"
    det_bytes = upstream_files.get(det_rel)
    if det_bytes is not None and sha256_bytes(det_bytes) == det_spec["sha256"]:
        print(f"OK (from upstream kit): {det_rel} ({len(det_bytes):,d} bytes)", flush=True)
    else:
        det_bytes = cached_download(
            cache_dir,
            det_spec["filename"],
            det_spec["url"],
            det_spec["sha256"],
            expected_bytes=det_spec["bytes"],
        )
    models[det_rel] = det_bytes

    # 2. ONNX Runtime CPU DLL (onnxruntime.dll): prefer upstream kit if SHA matches, else PyPI wheel
    ort_spec = spec["runtime"]
    ort_rel = f"models/ppocr/{ort_spec['filename']}"
    ort_bytes = upstream_files.get(ort_rel)
    if ort_bytes is not None and sha256_bytes(ort_bytes) == ort_spec["sha256"]:
        print(f"OK (from upstream kit): {ort_rel} ({len(ort_bytes):,d} bytes)", flush=True)
    else:
        whl_bytes = cached_download(
            cache_dir,
            ort_spec["upstream"]["filename"],
            ort_spec["upstream"]["url"],
            ort_spec["upstream"]["sha256"],
        )
        with ZipFile(io.BytesIO(whl_bytes)) as whl:
            ort_bytes = whl.read(ort_spec["member"])
        require(
            sha256_bytes(ort_bytes) == ort_spec["sha256"],
            f"Extracted {ort_spec['member']} SHA-256 mismatch",
        )
        print(f"OK (from wheel): {ort_rel} ({len(ort_bytes):,d} bytes)", flush=True)
    models[ort_rel] = ort_bytes

    # 3. PP-OCRv5 18k Recognizer (rec.onnx)
    rec_spec = spec["recognizer"]
    rec_rel = f"models/ppocr/{rec_spec['filename']}"
    models[rec_rel] = cached_download(
        cache_dir,
        rec_spec["filename"],
        rec_spec["url"],
        rec_spec["sha256"],
        expected_bytes=rec_spec["bytes"],
    )

    # 4. PP-OCRv5 18,383-symbol Dictionary (ppocr_keys_v1.txt)
    dict_spec = spec["dictionary"]
    dict_rel = f"models/ppocr/{dict_spec['filename']}"
    dict_cache = cache_dir / dict_spec["filename"]
    if dict_cache.is_file():
        cached_dict = dict_cache.read_bytes()
        if (
            sha256_bytes(cached_dict) == dict_spec["sha256"]
            and len(cached_dict) == dict_spec["bytes"]
        ):
            print(f"OK (cached): {dict_rel} ({len(cached_dict):,d} bytes)", flush=True)
            models[dict_rel] = cached_dict
    if dict_rel not in models:
        yml_bytes = cached_download(
            cache_dir,
            "ppocrv5_inference.yml",
            dict_spec["url"],
            dict_spec["upstream_yaml_sha256"],
        )
        dict_bytes = parse_character_dict(
            yml_bytes.decode("utf-8"),
            dict_spec["symbols"],
            dict_spec["sha256"],
        )
        require(
            len(dict_bytes) == dict_spec["bytes"],
            f"Dictionary size mismatch: expected {dict_spec['bytes']}, got {len(dict_bytes)}",
        )
        cache_dir.mkdir(parents=True, exist_ok=True)
        dict_cache.write_bytes(dict_bytes)
        print(
            f"OK (generated & verified): {dict_rel} ({dict_spec['symbols']} symbols, {len(dict_bytes):,d} bytes)",
            flush=True,
        )
        models[dict_rel] = dict_bytes

    return models


def render_release_notes(
    *,
    tag: str,
    version: str,
    commit: str,
    zip_name: str,
    zip_bytes_len: int,
    checks_text: str,
) -> str:
    short_commit = commit[:10]
    size_mb = zip_bytes_len / (1024 * 1024)
    return f"""## 友纪战力巡查终端 {tag}（国际服繁中版）

面向《卡厄思梦境》国际服繁体中文客户端（`com.smilegate.chaoszero.stove.google`）的 Windows x64 便携整合包，基于上游 `v{version}` 构建。

### 快速开始
1. 下载下方 `{zip_name}`（约 {size_mb:.1f} MB）并解压到任意目录。
2. 模拟器推荐使用 **MuMu**（支持 `1280×720` 与 `1920×1080` 横屏，驱动会自动缩放截图与触控坐标），游戏内语言设为 **繁體中文**。
3. 双击目录中的 **`启动-繁中版.cmd`** 启动程序：
   - 会自动将数据目录隔离至本目录下的 `data\\`，避免与国服版 `%LOCALAPPDATA%` 中的旧配置互相覆盖。

### 本包内置内容
- **`{EXE_NAME}`**：国际服繁中全流程适配版本（提交 `{short_commit}`），涵盖主界面、常规出击（战斗/事件/结算）、**S6 银河系灾害（播种进化 / 伊瑟雅 / 派遣支援所 / 採集行動 / 派遣支援 / 保存材料 / 伴生卡牌装备核销）**、S5 卡厄思连刷及繁中 OCR/UI 规则。
- **`resources/runtime-data.zip`**：双服运行资源 + 国际服繁中 S6 官方文本投影库与 17 件 S6 装备路线档案。
- **`models/ppocr/`**：上游 PP-OCRv5 18,383 字符识别模型 + DirectML 加速库，完整覆盖繁中游戏字库。

### SHA-256 校验值
```text
{checks_text.strip()}
```
"""


def build_release(args: argparse.Namespace) -> None:
    tag = args.tag.strip()
    require(bool(tag), "--tag must not be empty")

    cargo_toml = tomllib.loads(
        (ROOT / "apps" / "sugar-desktop" / "Cargo.toml").read_text(encoding="utf-8")
    )
    version = cargo_toml["package"]["version"]
    commit = git("rev-parse", "HEAD")

    exe_path: Path = args.exe.resolve()
    require(exe_path.is_file(), f"Release executable not found: {exe_path}")
    exe_bytes = exe_path.read_bytes()
    verify_pe_exe(exe_bytes, None if args.skip_commit_check else commit)

    runtime_path: Path = args.runtime.resolve()
    require(runtime_path.is_file(), f"TW runtime-data.zip not found: {runtime_path}")
    runtime_bytes = runtime_path.read_bytes()
    verify_runtime_zip(runtime_bytes)

    cache_dir: Path = (args.cache or (args.output / ".cache")).resolve()
    upstream_files = load_upstream_kit(cache_dir, args.upstream_kit)
    upstream_meta = json.loads(upstream_files["release.json"].decode("utf-8"))

    # Verify DirectML DLLs against upstream kit manifest
    directml_files: dict[str, bytes] = {}
    for rel, expected_sha in upstream_meta.get("directml_files", {}).items():
        require(rel in upstream_files, f"Upstream kit missing DirectML file: {rel}")
        data = upstream_files[rel]
        require(
            sha256_bytes(data) == expected_sha,
            f"Upstream DirectML SHA-256 mismatch for {rel}",
        )
        directml_files[rel] = data
    require(bool(directml_files), "No DirectML DLLs found in upstream kit")

    # WebView2Loader.dll: prefer upstream kit, verify against built DLL if present alongside exe
    webview_bytes = upstream_files["WebView2Loader.dll"]
    built_webview = exe_path.parent / "WebView2Loader.dll"
    if built_webview.is_file():
        require(
            built_webview.read_bytes() == webview_bytes,
            "Built WebView2Loader.dll differs from audited upstream WebView2Loader.dll",
        )

    # Collect & verify PP-OCRv5 18,383-char model bundle
    ocr_spec_path = ROOT / "docs" / "ocr-model-sources.json"
    ocr_spec_bytes = ocr_spec_path.read_bytes()
    ocr_spec = json.loads(ocr_spec_bytes.decode("utf-8"))
    ocr_models = collect_ocr_models(ocr_spec, upstream_files, cache_dir)

    # Assemble portable package files
    files: dict[str, bytes] = {
        EXE_NAME: exe_bytes,
        LAUNCHER_NAME: LAUNCHER_CONTENT.encode("ascii"),
        "WebView2Loader.dll": webview_bytes,
        "LICENSE": (ROOT / "LICENSE").read_bytes(),
        "model-sources.json": ocr_spec_bytes,
        UPSTREAM_NOTES_NAME: (ROOT / UPSTREAM_NOTES_NAME).read_bytes(),
        TW_README_NAME: TW_README_TEMPLATE.format(tag=tag, exe_name=EXE_NAME).encode("utf-8"),
        RUNTIME_REL: runtime_bytes,
    }
    for rel, data in upstream_files.items():
        if rel.startswith("licenses/"):
            files[rel] = data
    files.update(ocr_models)
    files.update(directml_files)

    zip_name = f"Sugar-{tag}-win-x64.zip"
    release_date = datetime.now(timezone.utc).strftime("%Y-%m-%d")
    meta = {
        "tag": tag,
        "version": version,
        "variant": "zh-TW-global",
        "commit": commit,
        "release_date": release_date,
        "package_name": zip_name,
        "exe_name": EXE_NAME,
        "exe_bytes": len(exe_bytes),
        "exe_sha256": sha256_bytes(exe_bytes),
        "runtime_data_bytes": len(runtime_bytes),
        "runtime_data_sha256": sha256_bytes(runtime_bytes),
        "ocr_models": {k: sha256_bytes(v) for k, v in sorted(ocr_models.items())},
        "directml_files": {k: sha256_bytes(v) for k, v in sorted(directml_files.items())},
    }
    release_json_bytes = (json.dumps(meta, ensure_ascii=False, indent=2) + "\n").encode("utf-8")
    files["release.json"] = release_json_bytes

    # Build deterministic ZIP in memory and verify every entry
    out_buf = io.BytesIO()
    with ZipFile(out_buf, "w", compression=ZIP_DEFLATED, compresslevel=6) as archive:
        for rel in sorted(files):
            archive.writestr(f"{PACKAGE_DIR}/{rel}", files[rel])
    package_bytes = out_buf.getvalue()
    verify_package_zip(package_bytes, files)

    checks = "".join(
        f"{sha256_bytes(data)}  {label}\n"
        for label, data in (
            (zip_name, package_bytes),
            (EXE_NAME, exe_bytes),
            (RUNTIME_REL, runtime_bytes),
        )
    )

    out_dir: Path = args.output.resolve()
    out_dir.mkdir(parents=True, exist_ok=True)
    (out_dir / zip_name).write_bytes(package_bytes)
    (out_dir / "SHA-256.txt").write_bytes(checks.encode("utf-8"))
    (out_dir / "release.json").write_bytes(release_json_bytes)

    if args.notes_out is not None:
        notes_text = render_release_notes(
            tag=tag,
            version=version,
            commit=commit,
            zip_name=zip_name,
            zip_bytes_len=len(package_bytes),
            checks_text=checks,
        )
        args.notes_out.parent.mkdir(parents=True, exist_ok=True)
        args.notes_out.write_text(notes_text, encoding="utf-8")

    print(f"\nBuilt and verified {out_dir / zip_name} ({len(package_bytes):,d} bytes)")
    print(checks, end="")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tag", required=True, help="Release tag, e.g. v0.2.22-tw.1")
    parser.add_argument(
        "--exe",
        type=Path,
        default=ROOT / "target" / "release" / "sugar-desktop.exe",
        help="Path to compiled sugar-desktop.exe",
    )
    parser.add_argument(
        "--runtime",
        type=Path,
        required=True,
        help="Path to Global zh-TW runtime-data.zip",
    )
    parser.add_argument(
        "--output",
        type=Path,
        required=True,
        help="Output directory for ZIP, SHA-256.txt, and release.json",
    )
    parser.add_argument(
        "--cache",
        type=Path,
        default=None,
        help="Directory for caching downloaded upstream kit & PP-OCRv5 models",
    )
    parser.add_argument(
        "--upstream-kit",
        type=Path,
        default=None,
        help="Optional local path to Sugar-v0.2.20-win-x64.zip",
    )
    parser.add_argument(
        "--notes-out",
        type=Path,
        default=None,
        help="Optional output path for generated Markdown release notes",
    )
    parser.add_argument(
        "--skip-commit-check",
        action="store_true",
        help="Skip verifying git HEAD commit inside the PE binary (local testing only)",
    )
    build_release(parser.parse_args())


if __name__ == "__main__":
    main()
