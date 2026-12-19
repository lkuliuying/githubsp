import { Select } from "@/components/ui/select";
import type { AssetPreference } from "@/lib/model";

export function AssetPreferenceFields({
  value,
  onChange,
  disabled = false,
}: {
  value: AssetPreference;
  onChange(value: AssetPreference): void;
  disabled?: boolean;
}) {
  return (
    <div className="asset-preferences">
      <label>
        目标平台
        <Select
          aria-label="目标平台"
          disabled={disabled}
          value={value.platform}
          onValueChange={(next) =>
            onChange({ ...value, platform: next as AssetPreference["platform"] })
          }
          options={[
            { value: "windows", label: "Windows" },
            { value: "macos", label: "macOS" },
            { value: "linux", label: "Linux" },
            { value: "any", label: "不限平台" },
          ]}
        />
      </label>
      <label>
        架构
        <Select
          aria-label="目标架构"
          disabled={disabled}
          value={value.architecture}
          onValueChange={(next) =>
            onChange({ ...value, architecture: next as AssetPreference["architecture"] })
          }
          options={[
            { value: "x64", label: "x64" },
            { value: "arm64", label: "ARM64" },
            { value: "x86", label: "x86" },
            { value: "any", label: "不限架构" },
          ]}
        />
      </label>
      <label>
        分发类型
        <Select
          aria-label="分发类型"
          disabled={disabled}
          value={value.package}
          onValueChange={(next) =>
            onChange({ ...value, package: next as AssetPreference["package"] })
          }
          options={[
            { value: "installer", label: "安装版" },
            { value: "portable", label: "便携版 / 压缩包" },
            { value: "any", label: "不限类型" },
          ]}
        />
      </label>
    </div>
  );
}
