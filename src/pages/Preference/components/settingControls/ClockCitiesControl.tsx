import { Button, Input, Select } from "antd";
import type { FC } from "react";
import { useEffect, useState } from "react";
import type { ClockCity } from "@/types/settings";
import type {
  PreferenceSetting,
  PreferenceSettingChangeHandler,
  SettingValue,
} from "../../types/preferences";

/** 常用城市与对应 IANA 时区；选中时若名称为空会自动带出城市名。 */
const ZONES: { city: string; label?: string; tz: string }[] = [
  { city: "Hong Kong", label: "香港", tz: "Asia/Hong_Kong" },
  { city: "Beijing", label: "北京", tz: "Asia/Shanghai" },
  { city: "Taipei", label: "台北", tz: "Asia/Taipei" },
  { city: "Tokyo", label: "东京", tz: "Asia/Tokyo" },
  { city: "Seoul", label: "首尔", tz: "Asia/Seoul" },
  { city: "Singapore", label: "新加坡", tz: "Asia/Singapore" },
  { city: "Kuala Lumpur", label: "吉隆坡", tz: "Asia/Kuala_Lumpur" },
  { city: "Bangkok", label: "曼谷", tz: "Asia/Bangkok" },
  { city: "Ho Chi Minh City", label: "胡志明市", tz: "Asia/Ho_Chi_Minh" },
  { city: "Jakarta", label: "雅加达", tz: "Asia/Jakarta" },
  { city: "Manila", label: "马尼拉", tz: "Asia/Manila" },
  { city: "New Delhi", label: "新德里", tz: "Asia/Kolkata" },
  { city: "Dubai", label: "迪拜", tz: "Asia/Dubai" },
  { city: "Istanbul", label: "伊斯坦布尔", tz: "Europe/Istanbul" },
  { city: "Moscow", label: "莫斯科", tz: "Europe/Moscow" },
  { city: "London", label: "伦敦", tz: "Europe/London" },
  { city: "Paris", label: "巴黎", tz: "Europe/Paris" },
  { city: "Berlin", label: "柏林", tz: "Europe/Berlin" },
  { city: "Amsterdam", label: "阿姆斯特丹", tz: "Europe/Amsterdam" },
  { city: "Zurich", label: "苏黎世", tz: "Europe/Zurich" },
  { city: "Stockholm", label: "斯德哥尔摩", tz: "Europe/Stockholm" },
  { city: "Madrid", label: "马德里", tz: "Europe/Madrid" },
  { city: "Rome", label: "罗马", tz: "Europe/Rome" },
  { city: "Cairo", label: "开罗", tz: "Africa/Cairo" },
  { city: "Johannesburg", label: "约翰内斯堡", tz: "Africa/Johannesburg" },
  { city: "New York", label: "纽约", tz: "America/New_York" },
  { city: "Toronto", label: "多伦多", tz: "America/Toronto" },
  { city: "Chicago", label: "芝加哥", tz: "America/Chicago" },
  { city: "Denver", label: "丹佛", tz: "America/Denver" },
  { city: "Los Angeles", label: "洛杉矶", tz: "America/Los_Angeles" },
  { city: "Vancouver", label: "温哥华", tz: "America/Vancouver" },
  { city: "Mexico City", label: "墨西哥城", tz: "America/Mexico_City" },
  { city: "Sao Paulo", label: "圣保罗", tz: "America/Sao_Paulo" },
  { city: "Buenos Aires", label: "布宜诺斯艾利斯", tz: "America/Argentina/Buenos_Aires" },
  { city: "Sydney", label: "悉尼", tz: "Australia/Sydney" },
  { city: "Melbourne", label: "墨尔本", tz: "Australia/Melbourne" },
  { city: "Perth", label: "珀斯", tz: "Australia/Perth" },
  { city: "Auckland", label: "奥克兰", tz: "Pacific/Auckland" },
  { city: "Honolulu", label: "檀香山", tz: "Pacific/Honolulu" },
  { city: "UTC", tz: "UTC" },
];

const ZONE_OPTIONS = ZONES.map((zone) => ({
  label: `${zone.label ?? zone.city} · ${zone.tz}`,
  value: zone.tz,
}));

interface ClockCitiesControlProps {
  disabled: boolean;
  onChange: PreferenceSettingChangeHandler;
  setting: PreferenceSetting;
  value: ClockCity[];
}

/**
 * 城市列表编辑：每行「名称 + 时区 + 删除」，底部「添加城市」。
 * 名称失焦/回车时保存；时区、删除、添加立即保存（每次保存会重建桌面卡片）。
 */
const ClockCitiesControl: FC<ClockCitiesControlProps> = (props) => {
  const { disabled, onChange, setting, value } = props;
  const [draft, setDraft] = useState<ClockCity[]>(value);

  useEffect(() => {
    setDraft(value);
  }, [value]);

  const commit = async (next: ClockCity[]) => {
    setDraft(next);
    await onChange(setting, next as unknown as SettingValue);
  };

  const updateName = (index: number, name: string) => {
    setDraft(draft.map((city, i) => (i === index ? { ...city, name } : city)));
  };

  const commitNames = async () => {
    const changed = draft.some((city, i) => city.name !== value[i]?.name);
    if (changed) await commit(draft);
  };

  const updateZone = async (index: number, tz: string) => {
    const zone = ZONES.find((item) => item.tz === tz);
    await commit(
      draft.map((city, i) => {
        if (i !== index) return city;
        // 名称为空，或仍是列表里的某个城市名时，跟着时区换成新城市的英文名。
        const known = ZONES.some((item) => {
          return item.city === city.name.trim() || item.label === city.name.trim();
        });
        const name =
          !city.name.trim() || known ? (zone?.city ?? city.name) : city.name;
        return { ...city, name, tz };
      }),
    );
  };

  const remove = async (index: number) => {
    await commit(draft.filter((_, i) => i !== index));
  };

  const add = async () => {
    await commit([...draft, { name: "Tokyo", tz: "Asia/Tokyo" }]);
  };

  const move = async (index: number, delta: number) => {
    const target = index + delta;
    if (target < 0 || target >= draft.length) return;
    const next = [...draft];
    [next[index], next[target]] = [next[target], next[index]];
    await commit(next);
  };

  return (
    <div className="flex w-[322px] flex-col gap-2">
      {draft.map((city, index) => {
        return (
          <div className="flex items-center gap-0.5" key={`${index}-${city.tz}`}>
            <Input
              className="w-[106px] shrink-0"
              disabled={disabled}
              maxLength={20}
              onBlur={commitNames}
              onChange={(event) => updateName(index, event.target.value)}
              onPressEnter={commitNames}
              placeholder="City"
              value={city.name}
            />
            <Select
              className="min-w-0 flex-1"
              disabled={disabled}
              onChange={(tz) => updateZone(index, tz)}
              optionFilterProp="label"
              options={
                ZONE_OPTIONS.some((option) => option.value === city.tz)
                  ? ZONE_OPTIONS
                  : [...ZONE_OPTIONS, { label: city.tz, value: city.tz }]
              }
              popupMatchSelectWidth={false}
              showSearch
              value={city.tz}
            />
            <Button
              disabled={disabled || index === 0}
              icon={<i className="i-lucide:chevron-up inline-block size-4" />}
              onClick={() => move(index, -1)}
              size="small"
              type="text"
            />
            <Button
              danger
              disabled={disabled}
              icon={<i className="i-lucide:trash-2 inline-block size-4" />}
              onClick={() => remove(index)}
              size="small"
              type="text"
            />
          </div>
        );
      })}

      <Button
        disabled={disabled}
        icon={<i className="i-lucide:plus inline-block size-4" />}
        onClick={add}
        type="dashed"
      >
        添加城市
      </Button>
    </div>
  );
};

export default ClockCitiesControl;
