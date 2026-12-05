interface SkillSwitchProps {
  checked: boolean;
  label: string;
  testId: string;
  /** The switch shows its state but cannot be changed. */
  disabled?: boolean;
  onToggle: () => void;
}

/** The on/off switch of one skill, in the Skills view and Settings. */
export function SkillSwitch({ checked, label, testId, disabled = false, onToggle }: SkillSwitchProps) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      data-testid={testId}
      disabled={disabled}
      onClick={onToggle}
      className={`relative mt-0.5 inline-flex h-5 w-9 flex-shrink-0 rounded-full border-2 border-transparent transition-colors ${
        checked ? 'bg-primary-600' : 'bg-gray-300'
      }`}
    >
      <span
        className={`inline-block h-4 w-4 transform rounded-full bg-white shadow transition ${
          checked ? 'translate-x-4' : 'translate-x-0'
        }`}
      />
    </button>
  );
}
