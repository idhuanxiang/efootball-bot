param(
    [string]$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "../..")).Path
)

$ErrorActionPreference = "Stop"
$root = (Resolve-Path -LiteralPath $RepoRoot).Path
$violations = [System.Collections.Generic.List[string]]::new()

function Rel-Path([string]$path) {
    $normRoot = $root.Replace('\', '/').TrimEnd('/')
    $normPath = $path.Replace('\', '/')
    if ($normPath.StartsWith($normRoot + '/', [System.StringComparison]::OrdinalIgnoreCase)) {
        return $normPath.Substring($normRoot.Length + 1)
    }
    return $normPath
}

function Add-Violation([string]$rule, [string]$path, [int]$line, [string]$message) {
    $rel = Rel-Path $path
    if ($line -gt 0) {
        $violations.Add("${rule}: ${rel}:${line}: ${message}")
    } else {
        $violations.Add("${rule}: ${rel}: ${message}")
    }
}

function Assert-File([string]$rule, [string]$path, [string]$message) {
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
        Add-Violation $rule $path 0 $message
        return $false
    }
    return $true
}

# Strip /* ... */ (including nested) and // ... comments while respecting string
# literals and preserving line numbers, and skip individual #[cfg(test)] items
# instead of truncating the entire rest of the file.
function Get-ProdLines([string]$path) {
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { return @() }
    $rawLines = [System.IO.File]::ReadAllLines($path)
    $result = [System.Collections.Generic.List[object]]::new()
    $blockDepth = 0
    $skipState = "none" # "none" | "await_item" | "in_brace"
    $skipBraceDepth = 0

    for ($i = 0; $i -lt $rawLines.Count; $i++) {
        $line = $rawLines[$i]
        $lineNo = $i + 1
        $sb = [System.Text.StringBuilder]::new()
        $j = 0
        $inString = $false
        $escaped = $false
        while ($j -lt $line.Length) {
            if ($blockDepth -gt 0) {
                if ($j + 1 -lt $line.Length -and $line[$j] -eq '/' -and $line[$j + 1] -eq '*') {
                    $blockDepth++
                    $j += 2
                } elseif ($j + 1 -lt $line.Length -and $line[$j] -eq '*' -and $line[$j + 1] -eq '/') {
                    $blockDepth--
                    $j += 2
                } else {
                    $j++
                }
            } elseif ($inString) {
                $ch = $line[$j]
                [void]$sb.Append($ch)
                if ($escaped) {
                    $escaped = $false
                } elseif ($ch -eq '\') {
                    $escaped = $true
                } elseif ($ch -eq '"') {
                    $inString = $false
                }
                $j++
            } else {
                if ($j + 1 -lt $line.Length -and $line[$j] -eq '/' -and $line[$j + 1] -eq '/') {
                    break
                } elseif ($j + 1 -lt $line.Length -and $line[$j] -eq '/' -and $line[$j + 1] -eq '*') {
                    $blockDepth++
                    $j += 2
                } elseif ($line[$j] -eq '"') {
                    $inString = $true
                    [void]$sb.Append($line[$j])
                    $j++
                } else {
                    [void]$sb.Append($line[$j])
                    $j++
                }
            }
        }
        $code = $sb.ToString()

        if ($skipState -eq "none" -and $code -match '^\s*#\s*\[\s*cfg\s*\(\s*test\s*\)\s*\]') {
            $skipState = "await_item"
            $skipBraceDepth = 0
            continue
        }
        if ($skipState -ne "none") {
            $trimmed = $code.Trim()
            if ($skipState -eq "await_item" -and ($trimmed -eq "" -or $trimmed.StartsWith("#["))) {
                continue
            }
            $inStr2 = $false
            $esc2 = $false
            $sawBrace = $false
            for ($k = 0; $k -lt $code.Length; $k++) {
                $c = $code[$k]
                if ($inStr2) {
                    if ($esc2) { $esc2 = $false }
                    elseif ($c -eq '\') { $esc2 = $true }
                    elseif ($c -eq '"') { $inStr2 = $false }
                    continue
                }
                if ($c -eq '"') {
                    $inStr2 = $true
                } elseif ($c -eq '{') {
                    $skipBraceDepth++
                    $skipState = "in_brace"
                    $sawBrace = $true
                } elseif ($c -eq '}') {
                    if ($skipBraceDepth -gt 0) {
                        $skipBraceDepth--
                        if ($skipState -eq "in_brace" -and $skipBraceDepth -eq 0) {
                            $skipState = "none"
                        }
                    }
                } elseif ($c -eq ';' -and $skipState -eq "await_item" -and -not $sawBrace) {
                    $skipState = "none"
                }
            }
            continue
        }

        $result.Add([pscustomobject]@{ Line = $lineNo; Text = $code })
    }
    return $result
}

function Assert-NoPattern([string]$rule, [string]$path, [string]$pattern, [string]$message) {
    foreach ($entry in (Get-ProdLines $path)) {
        if ($entry.Text -match $pattern) {
            Add-Violation $rule $path $entry.Line $message
        }
    }
}

$contracts = Join-Path $root "v2/crates/v2-bot/src/contracts.rs"
$perception = Join-Path $root "v2/crates/v2-bot/src/perception.rs"
$predicates = Join-Path $root "v2/crates/v2-bot/src/screen_predicates.rs"
$postMatch = Join-Path $root "v2/crates/v2-bot/src/post_match.rs"
$engine = Join-Path $root "v2/crates/v2-bot/src/engine.rs"
$sideChannels = Join-Path $root "v2/crates/v2-bot/src/engine/side_channels.rs"
$scenariosDir = Join-Path $root "v2/crates/v2-bot/src/scenarios"
$visionLib = Join-Path $root "v2/crates/v2-vision/src/lib.rs"
$visionSrcDir = Join-Path $root "v2/crates/v2-vision/src"
$modulesDoc = Join-Path $root "docs/MODULES.md"
$legacyModulesDoc = Join-Path $root "docs/MODULES-legacy-csharp.md"
$legacyGuard = Join-Path $root "tools/arch-guard/arch-guard.ps1"

# Rule 8: Docs and legacy guard presence.
[void](Assert-File "RUST-ARCH-DOCS-AND-LEGACY-GUARD" $modulesDoc "missing docs/MODULES.md")
[void](Assert-File "RUST-ARCH-DOCS-AND-LEGACY-GUARD" $legacyModulesDoc "missing docs/MODULES-legacy-csharp.md")
[void](Assert-File "RUST-ARCH-DOCS-AND-LEGACY-GUARD" $legacyGuard "missing tools/arch-guard/arch-guard.ps1")

# Rule 1: Shared contracts must stay leaf-like.
if (Assert-File "RUST-ARCH-CONTRACTS-LEAF" $contracts "missing v2-bot/src/contracts.rs") {
    Assert-NoPattern "RUST-ARCH-CONTRACTS-LEAF" $contracts `
        'crate::(popup_brain|match_brain|scenarios|engine|perception|post_match)\b' `
        "contracts.rs must not depend on higher-level or business modules"
}

# Rule 2: No perception -> popup_brain cycle.
if (Assert-File "RUST-ARCH-NO-PERCEPTION-POPUP-CYCLE" $perception "missing v2-bot/src/perception.rs") {
    Assert-NoPattern "RUST-ARCH-NO-PERCEPTION-POPUP-CYCLE" $perception `
        'crate::(popup_brain|scenarios|engine)\b' `
        "perception.rs must not depend on popup_brain, scenarios, or engine"
}

# Rule 3: Shared predicates must stay pure of scenarios and engine.
if (Assert-File "RUST-ARCH-SCREEN-PREDICATES-PURE" $predicates "missing v2-bot/src/screen_predicates.rs") {
    Assert-NoPattern "RUST-ARCH-SCREEN-PREDICATES-PURE" $predicates `
        'crate::(scenarios|engine)\b' `
        "screen_predicates.rs must not depend on scenarios or engine"
}

# Rule 4: post_match must not depend directly on scenario modules.
if (Assert-File "RUST-ARCH-POST-MATCH-NO-SCENARIO" $postMatch "missing v2-bot/src/post_match.rs") {
    Assert-NoPattern "RUST-ARCH-POST-MATCH-NO-SCENARIO" $postMatch `
        'crate::scenarios::(weekly|my_league|ai_ladder|stud)\b' `
        "post_match.rs must not depend directly on scenario modules"
}

# Rule 5: No cross-scenario *Scenario references, state calls, or non-whitelisted cross imports.
$scenarioTypeOwners = @{
    "MyLeagueScenario" = "my_league"
    "WeeklyScenario"   = "weekly"
    "AiLadderScenario" = "ai_ladder"
    "StudScenario"     = "stud"
}
$allowedReadOnly = @("classify_weekly", "is_weekly_only", "WkScreen", "classify_ai_ladder", "AlScreen")
$scenarioModules = @("my_league", "weekly", "ai_ladder", "stud")

if (Test-Path -LiteralPath $scenariosDir -PathType Container) {
    # Enumerate each known owner directly. FileInfo.FullName can canonicalize
    # path aliases (including 8.3 temp paths), so deriving the owner by
    # stripping a string prefix from FullName can silently skip violations.
    $scenFiles = foreach ($owner in $scenarioModules) {
        $moduleFile = Join-Path $scenariosDir ($owner + ".rs")
        $moduleDir = Join-Path $scenariosDir $owner
        if (Test-Path -LiteralPath $moduleFile -PathType Leaf) {
            [pscustomobject]@{ Owner = $owner; File = Get-Item -LiteralPath $moduleFile }
        }
        if (Test-Path -LiteralPath $moduleDir -PathType Container) {
            Get-ChildItem -LiteralPath $moduleDir -Recurse -Filter "*.rs" -File |
                Where-Object { $_.Name -notlike "tests*.rs" } |
                ForEach-Object { [pscustomobject]@{ Owner = $owner; File = $_ } }
        }
    }
    foreach ($ownedFile in $scenFiles) {
        $owner = $ownedFile.Owner
        $f = $ownedFile.File

        foreach ($entry in (Get-ProdLines $f.FullName)) {
            $text = $entry.Text
            foreach ($typeName in $scenarioTypeOwners.Keys) {
                if ($scenarioTypeOwners[$typeName] -ne $owner -and $text -match "\b${typeName}\b") {
                    Add-Violation "RUST-ARCH-SCENARIO-NO-CROSS-WRITE" $f.FullName $entry.Line `
                        "scenario '$owner' must not reference foreign type '$typeName'"
                }
            }
            $crossMatches = [regex]::Matches($text, '(?:crate::scenarios|super)::(weekly|my_league|ai_ladder|stud)::([A-Za-z0-9_]+)')
            foreach ($m in $crossMatches) {
                $target = $m.Groups[1].Value
                $symbol = $m.Groups[2].Value
                if ($target -eq $owner) { continue }
                if ($symbol -match '^(new|buy|train|buy_and_train|swap_test|step|reset)$') {
                    Add-Violation "RUST-ARCH-SCENARIO-NO-CROSS-WRITE" $f.FullName $entry.Line `
                        "scenario '$owner' must not call foreign constructor/state method '${target}::${symbol}'"
                } elseif ($allowedReadOnly -notcontains $symbol) {
                    Add-Violation "RUST-ARCH-SCENARIO-NO-CROSS-WRITE" $f.FullName $entry.Line `
                        "scenario '$owner' uses non-whitelisted foreign symbol '${target}::${symbol}'"
                }
            }
        }
    }
} else {
    Add-Violation "RUST-ARCH-SCENARIO-NO-CROSS-WRITE" $scenariosDir 0 "missing scenarios directory"
}

# Rule 6: engine.rs and engine/side_channels.rs dispatch via Scenario trait.
foreach ($engFile in @($engine, $sideChannels)) {
    if (Assert-File "RUST-ARCH-ENGINE-TRAIT-DISPATCH" $engFile "missing engine file") {
        Assert-NoPattern "RUST-ARCH-ENGINE-TRAIT-DISPATCH" $engFile `
            '\b(MyLeagueScenario|WeeklyScenario|AiLadderScenario|StudScenario)\b' `
            "engine must not reference concrete *Scenario types in production code"
        Assert-NoPattern "RUST-ARCH-ENGINE-TRAIT-DISPATCH" $engFile `
            'scenarios::weekly::(is_pause_without_skip|describe_weekly_screen|WEEKLY_COMPLETED_STOP_REASON)\b' `
            "engine must dispatch weekly hooks via Scenario trait"
        Assert-NoPattern "RUST-ARCH-ENGINE-TRAIT-DISPATCH" $engFile `
            'scenarios::stud::describe_stud_screen\b' `
            "engine must dispatch stud screen labels via Scenario trait"
        Assert-NoPattern "RUST-ARCH-ENGINE-TRAIT-DISPATCH" $engFile `
            'scenarios::ai_ladder::describe_ai_ladder_screen\b' `
            "engine must dispatch ai_ladder screen labels via Scenario trait"
    }
}

# Rule 7: Live v2-vision uses formal 11-class contract only.
if (Assert-File "RUST-ARCH-VISION-11-CLASS-ONLY" $visionLib "missing v2-vision/src/lib.rs") {
    $visionProdText = ((Get-ProdLines $visionLib) | ForEach-Object { $_.Text }) -join "`n"
    if ($visionProdText -notmatch '\bYOLO_CLASSES_11\b') {
        Add-Violation "RUST-ARCH-VISION-11-CLASS-ONLY" $visionLib 0 "v2-vision/src/lib.rs must expose YOLO_CLASSES_11"
    }
    if ($visionProdText -notmatch '\bcompatible_yolo_classes\b') {
        Add-Violation "RUST-ARCH-VISION-11-CLASS-ONLY" $visionLib 0 "v2-vision/src/lib.rs must validate compatible_yolo_classes"
    }
    $visionFiles = Get-ChildItem -LiteralPath $visionSrcDir -Recurse -Filter "*.rs" -File |
        Where-Object { $_.Name -notlike "tests*.rs" }
    foreach ($vf in $visionFiles) {
        Assert-NoPattern "RUST-ARCH-VISION-11-CLASS-ONLY" $vf.FullName '\bYOLO_CLASSES\b' `
            "legacy 9-class YOLO_CLASSES must not appear in live v2-vision production code"
        Assert-NoPattern "RUST-ARCH-VISION-11-CLASS-ONLY" $vf.FullName '\blegacy_live_id\b' `
            "legacy_live_id mapping must not exist in live v2-vision production code"
        Assert-NoPattern "RUST-ARCH-VISION-11-CLASS-ONLY" $vf.FullName '\bYOLO_CLASSES_16\b' `
            "candidate 16-class YOLO_CLASSES_16 must not appear in live v2-vision production code"
    }
}

if ($violations.Count -gt 0) {
    foreach ($v in $violations) {
        Write-Host $v
    }
    Write-Host "Rust architecture guard failed with $($violations.Count) violation(s)"
    exit 1
}

Write-Output "Rust architecture guard passed (8 rules)"
