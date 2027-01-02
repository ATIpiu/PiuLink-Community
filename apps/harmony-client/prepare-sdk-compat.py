"""Prepare pinned upstream ArkTS files for the installed HarmonyOS compiler."""
import json
import os
from pathlib import Path

ets = Path("entry/src/main/ets")
params = ets / "common/PageParams.ets"
source = params.read_text(encoding="utf-8")
if "'TerminalPage'" not in source:
    if "  | 'UpdatePage'" not in source:
        raise ValueError("Expected UpdatePage route in PageParams.ets")
    params.write_text(source.replace("  | 'UpdatePage'", "  | 'UpdatePage'\n  | 'TerminalPage'\n  | 'TransferPage'"), encoding="utf-8")

sdk = Path(os.environ.get("DEVECO_SDK_HOME") or os.environ.get("OHOS_SDK_HOME", ""))
metadata = sdk / "default/sdk-pkg.json"
api = int(json.loads(metadata.read_text(encoding="utf-8"))["data"]["apiVersion"]) if metadata.exists() else 24
if api < 26:
    # The permission checks remain intact. API 24 lacks the suppression annotation.
    for filename in ("utils/BackgroundImageUtil", "components/BackgroundImage",
                     "service/streaming/StreamIMEManager", "components/CustomKeyOverlay",
                     "service/clipboard/ClipboardSyncService"):
        path = ets / (filename + ".ets")
        lines = path.read_text(encoding="utf-8").splitlines(keepends=True)
        path.write_text("".join(line for line in lines if not (
            line.strip().startswith("@SuppressWarnings(") and
            "SuppressWarningsType.PERMISSION" in line)), encoding="utf-8")

    # API 26 introduced per-socket priority. Keep the supported scene API and its cleanup.
    path = ets / "service/network/NetworkBoostService.ets"
    source = path.read_text(encoding="utf-8")
    if "netBoost.DataFlowDesc" in source:
        source = source.replace("private dataFlowSupported: boolean = true;", "private dataFlowSupported: boolean = false;")
        first = source.index("\n", source.index("  private registerOneFlow("))
        last = source.index("\n  }", first)
        source = source[:first] + "\n    // Optional per-socket priority requires SDK 26." + source[last:]
        first = source.index("    const flows =", source.index("  private clearDataFlowDesc("))
        last = source.index("    if (this.registeredFlows.length > 0 || !this.sceneEntered)", first)
        source = source[:first] + source[last:]
        if "netBoost.DataFlowDesc" in source or "private dataFlowSupported: boolean = false;" not in source:
            raise ValueError("Unexpected NetworkBoostService implementation")
        path.write_text(source, encoding="utf-8")
