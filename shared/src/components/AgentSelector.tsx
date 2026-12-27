import { useCallback, useRef, useState, type ReactNode } from "react";
import { Platform, StyleSheet, Text, TouchableOpacity, View } from "react-native";
import { colors } from "../theme/colors";
import { spacing } from "../theme/spacing";
import type { AgentEffort, AgentModelOption, AgentSelection, ProcessProvider } from "../types/process";
import { AGENT_EFFORT_OPTIONS, defaultAgentEffort, isSyntheticAgentModel } from "../types/process";
import { agentSelectionLabel, labelForProvider, modelPickerLabel } from "../util/agent";
import { geminiBaseModel, geminiModelEffort, groupAgentModelOptions } from "../util/agentModels";
import { JobKindIcon } from "./JobKindIcon";
import { MachineActionButton, MachineSettingsIcon } from "../machines/Onboarding";
import { PopupMenu, type PopupMenuItem } from "./PopupMenu";

export type AgentSelectorProps = {
  modelOptions?: AgentModelOption[];
  machinePicker?: ReactNode;
  folder?: { picker: (edit: () => void) => ReactNode; editor: (done: () => void) => ReactNode };
  provider?: ProcessProvider | null;
  model?: string | null;
  effort?: AgentEffort | null;
  modelEditor?: ReactNode;
  onOpen?: () => boolean | void | Promise<boolean | void>;
  onChange: (selection: AgentSelection) => void | Promise<void>;
  includeDefault?: boolean;
  onSelectDefault?: () => void | Promise<void>;
  includeShell?: boolean;
  defaultLabel?: string;
  mode?: "plus" | "button" | "start";
  label?: string;
  disabled?: boolean;
  fullWidth?: boolean;
  nativeBottomInset?: number;
};

export function AgentSelector({
  modelOptions = [],
  machinePicker,
  folder,
  modelEditor,
  onOpen,
  provider,
  model,
  effort,
  onChange,
  includeDefault = false,
  onSelectDefault,
  includeShell = false,
  defaultLabel = "Default",
  mode = "button",
  label,
  disabled = false,
  fullWidth = false,
  nativeBottomInset = 88,
}: AgentSelectorProps) {
  const [menuOpen, setMenuOpen] = useState(false);
  const [stage, setStage] = useState<"model" | "effort" | "edit" | "folder">("model");
  const [folderReturn, setFolderReturn] = useState<"model" | "effort">("model");
  const [menuPos, setMenuPos] = useState<{ top: number; left: number } | null>(null);
  const [pending, setPending] = useState<{ provider: ProcessProvider; modelId: string | null; defaultEffort: AgentEffort | null; effortModels?: AgentModelOption["effortModels"] } | null>(null);
  const buttonRef = useRef<any>(null);
  const openingRef = useRef(false);

  const resetMenu = useCallback(() => {
    setMenuOpen(false);
    setStage("model");
    setPending(null);
  }, []);

  const openMenu = useCallback(async (event: any) => {
    if (disabled || openingRef.current) return;
    if (menuOpen) {
      resetMenu();
      return;
    }
    openingRef.current = true;
    try {
      const opening = onOpen?.();
      if (opening && typeof opening === "object" && "then" in opening) {
        if (await opening === false) return;
      } else if (opening === false) return;
    } finally {
      openingRef.current = false;
    }
    if (mode === "plus" || mode === "start") {
      setMenuOpen(true);
      return;
    }
    if (Platform.OS === "web") {
      const node = event?.currentTarget ?? event?.target;
      const rect = node?.getBoundingClientRect?.();
      if (rect) setMenuPos({ top: rect.bottom + 6, left: rect.right });
      setMenuOpen(true);
      return;
    }
    if (buttonRef.current?.measureInWindow) {
      buttonRef.current.measureInWindow((x: number, y: number, _width: number, height: number) => {
        setMenuPos({ top: y + height + 6, left: x });
        setMenuOpen(true);
      });
      return;
    }
    setMenuOpen(true);
  }, [disabled, menuOpen, mode, onOpen, resetMenu]);

  const editFolder = () => {
    setFolderReturn(stage === "effort" ? "effort" : "model");
    setStage("folder");
  };
  const back = () => setStage(stage === "folder" ? folderReturn : "model");

  const chooseModel = useCallback((nextProvider: ProcessProvider, nextModel: string | null, effortModels?: AgentModelOption["effortModels"]) => {
    if (nextProvider === "shell") {
      resetMenu();
      void onChange({ provider: nextProvider, modelId: nextModel, effort: null });
      return;
    }
    setPending({
      provider: nextProvider,
      modelId: nextModel,
      defaultEffort: effortModels ? geminiModelEffort(nextModel) : defaultAgentEffort(nextProvider, nextModel),
      effortModels,
    });
    setStage("effort");
    setMenuOpen(true);
  }, [onChange, resetMenu]);

  const chooseEffort = useCallback((nextEffort: AgentEffort) => {
    if (!pending) return;
    const selection: AgentSelection = {
      provider: pending.provider,
      modelId: pending.effortModels?.[nextEffort] ?? pending.modelId,
      effort: nextEffort,
    };
    resetMenu();
    void onChange(selection);
  }, [onChange, pending, resetMenu]);

  const modelItems: PopupMenuItem[] = [];
  if (includeDefault) {
    modelItems.push({
      type: "item",
      label: defaultLabel,
      active: provider == null && model == null && effort == null,
      onPress: () => {
        resetMenu();
        void onSelectDefault?.();
      },
    });
    if (modelOptions.length > 0 || includeShell) modelItems.push({ type: "separator" });
  }

  groupAgentModelOptions(modelOptions)
    .filter((option) => option.provider !== "shell" && !isSyntheticAgentModel(option.modelId))
    .forEach((option) => {
      modelItems.push({
        type: "item",
        label: modelPickerLabel(option.effortModels && option.modelId ? geminiBaseModel(option.modelId) : option.modelId, option.label),
        hint: labelForProvider(option.provider),
        active: provider === option.provider && ((model ?? null) === option.modelId || Object.values(option.effortModels ?? {}).includes(model ?? "")),
        icon: <JobKindIcon kind={option.provider} size={16} compact bare />,
        keepOpen: true,
        onPress: () => chooseModel(option.provider, option.modelId, option.effortModels),
      });
    });

  if (includeShell) {
    if (modelItems.length > 0 && modelItems[modelItems.length - 1]?.type !== "separator") {
      modelItems.push({ type: "separator" });
    }
    modelItems.push({
      type: "item",
      label: "Terminal",
      hint: labelForProvider("shell"),
      active: provider === "shell",
      icon: <JobKindIcon kind="shell" size={16} compact bare />,
      onPress: () => chooseModel("shell", null),
    });
  }

  const effortItems: PopupMenuItem[] = AGENT_EFFORT_OPTIONS.filter((option) => !pending?.effortModels || pending.effortModels[option.value]).map((option) => ({
    type: "item" as const,
    label: option.label,
    color: option.color,
    active: effort === option.value || (stage === "effort" && pending?.defaultEffort === option.value),
    icon: <View style={[styles.effortDot, { backgroundColor: option.color }]} />,
    onPress: () => chooseEffort(option.value),
  }));

  const hasSelection = provider != null || model != null || effort != null;
  const buttonLabel = hasSelection
    ? agentSelectionLabel(provider, model, effort)
    : (label ?? (includeDefault ? defaultLabel : "Choose agent"));

  return (
    <View style={[styles.wrap, fullWidth && styles.fullWidth]}>
      {mode === "start" ? (
        <MachineActionButton label={buttonLabel} onPress={() => openMenu(null)} disabled={disabled} style={styles.startButton} />
      ) : <TouchableOpacity
        ref={buttonRef}
        accessibilityRole="button"
        accessibilityLabel={mode === "plus" ? "Add agent" : buttonLabel}
        onPress={openMenu}
        disabled={disabled}
        style={[
          mode === "plus" ? styles.plusButton : styles.button,
          fullWidth && styles.buttonFullWidth,
          disabled && styles.disabled,
        ]}
        activeOpacity={0.65}
        hitSlop={mode === "plus" ? { top: 6, bottom: 6, left: 6, right: 6 } : undefined}
      >
        {mode === "plus" ? (
          <Text style={styles.plusText}>+</Text>
        ) : (
          <>
            <Text style={styles.buttonText} numberOfLines={1}>{buttonLabel}</Text>
            <Text style={styles.chevron}>{"\u25BE"}</Text>
          </>
        )}
      </TouchableOpacity>}
      {menuOpen && (
        <PopupMenu
          presentation={mode === "plus" || mode === "start" ? "bottom-sheet" : "popup"}
          title={stage === "model" ? "Add agent" : stage === "edit" ? "Edit models" : stage === "folder" ? "Agent folder" : "Choose effort"}
          onBack={stage !== "model" ? back : resetMenu}
          autoFocus={mode === "plus" || mode === "start"}
          items={stage === "model" ? modelItems : [
            ...(Platform.OS === "ios" ? [] : [{ type: "item" as const, label: stage === "folder" ? "Back" : "Back to models", keepOpen: true, onPress: back }]),
            ...(stage === "effort" ? effortItems : []),
          ]}
          headerAction={stage === "model" && modelEditor ? (
            <TouchableOpacity accessibilityRole="button" accessibilityLabel="Edit models" onPress={() => setStage("edit")} style={styles.editModelsButton}>
              <MachineSettingsIcon />
            </TouchableOpacity>
          ) : undefined}
          content={stage === "edit" ? modelEditor : stage === "folder" ? folder?.editor(back) : undefined}
          footer={stage === "edit" || stage === "folder" ? undefined : folder ? <>{machinePicker}{folder.picker(editFolder)}</> : machinePicker}
          position={menuPos}
          onClose={resetMenu}
          triggerRef={buttonRef}
          initialHighlight={false}
          nativeBottomInset={nativeBottomInset}
        />
      )}
    </View>
  );
}

const styles = StyleSheet.create({
  wrap: {
    position: "relative",
  },
  fullWidth: {
    flex: 1,
  },
  startButton: {
    alignSelf: "stretch",
  },
  plusButton: {
    width: Platform.OS === "web" ? 28 : 34,
    height: Platform.OS === "web" ? 28 : 34,
    borderRadius: 999,
    backgroundColor: colors.groupedSurface,
    borderWidth: 1,
    borderColor: colors.border,
    alignItems: "center",
    justifyContent: "center",
  },
  plusText: {
    color: colors.textSecondary,
    fontSize: Platform.OS === "web" ? 18 : 22,
    lineHeight: Platform.OS === "web" ? 20 : 24,
    fontWeight: "400",
  },
  button: {
    minHeight: 36,
    borderRadius: 8,
    paddingHorizontal: spacing.sm,
    flexDirection: "row",
    alignItems: "center",
    gap: spacing.sm,
    backgroundColor: colors.groupedSurface,
    borderWidth: 1,
    borderColor: colors.border,
  },
  buttonFullWidth: {
    justifyContent: "space-between",
  },
  buttonText: {
    color: colors.text,
    fontSize: 13,
    fontWeight: "600",
    flexShrink: 1,
  },
  chevron: {
    color: colors.textMuted,
    fontSize: 9,
  },
  editModelsButton: { width: 44, height: 44, alignItems: "center", justifyContent: "center" },
  effortDot: {
    width: 10,
    height: 10,
    borderRadius: 5,
  },
  disabled: {
    opacity: 0.45,
  },
});
