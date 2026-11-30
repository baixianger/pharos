"use client"

import * as React from "react"
import { Toggle as TogglePrimitive } from "@base-ui/react/toggle"
import { ToggleGroup as ToggleGroupPrimitive } from "@base-ui/react/toggle-group"
import { type VariantProps } from "class-variance-authority"
import { cn } from "cn"

import { toggleVariants } from "@/components/ui/toggle"

const ToggleGroupContext = React.createContext<
  VariantProps<typeof toggleVariants> & {
    spacing?: number
    orientation?: "horizontal" | "vertical"
    isMultiple?: boolean
    selection?: readonly string[]
  }
>({
  size: "default",
  variant: "default",
  spacing: 2,
  orientation: "horizontal",
  isMultiple: false,
  selection: [],
})

type ToggleGroupSelectionProps = {
  /** Compatibility: `"multiple"` maps to `multiple`; `"single"` is default. */
  type?: "single" | "multiple"
  multiple?: boolean
  spacing?: number
  orientation?: "horizontal" | "vertical"
  value?: string | readonly string[]
  defaultValue?: string | readonly string[]
  // Loose for React setState compatibility across single/multiple modes.
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  onValueChange?: (value: any) => void
}

function ToggleGroup({
  className,
  variant,
  size,
  shape,
  spacing = 2,
  orientation = "horizontal",
  children,
  type,
  multiple,
  value,
  defaultValue,
  onValueChange,
  ...props
}: Omit<ToggleGroupPrimitive.Props, "value" | "defaultValue" | "onValueChange" | "multiple"> &
  VariantProps<typeof toggleVariants> &
  ToggleGroupSelectionProps) {
  const isMultiple = multiple ?? type === "multiple"
  const normalizedValue =
    value === undefined ? undefined : Array.isArray(value) ? value : value ? [value] : []
  const normalizedDefault =
    defaultValue === undefined
      ? undefined
      : Array.isArray(defaultValue)
        ? defaultValue
        : defaultValue
          ? [defaultValue]
          : []
  const isControlled = value !== undefined
  const [uncontrolled, setUncontrolled] = React.useState<readonly string[]>(
    normalizedDefault ?? [],
  )
  const selection = isControlled ? (normalizedValue ?? []) : uncontrolled
  return (
    <ToggleGroupPrimitive
      data-slot="toggle-group"
      data-variant={variant}
      data-size={size}
      data-spacing={spacing}
      data-orientation={orientation}
      role={isMultiple ? undefined : "radiogroup"}
      style={{ "--gap": spacing } as React.CSSProperties}
      className={cn(
        "group/toggle-group flex w-fit flex-row items-center gap-[--spacing(var(--gap))] rounded-md data-[size=sm]:rounded-[min(var(--radius-md),8px)] data-vertical:flex-col data-vertical:items-stretch",
        className
      )}
      multiple={isMultiple}
      value={normalizedValue}
      defaultValue={normalizedDefault}
      onValueChange={(groupValue) => {
        if (!isControlled) setUncontrolled(groupValue)
        if (!onValueChange) return
        if (isMultiple || Array.isArray(value) || Array.isArray(defaultValue)) {
          onValueChange(groupValue)
          return
        }
        onValueChange(groupValue[0] ?? "")
      }}
      {...props}
    >
      <ToggleGroupContext.Provider
        value={{ variant, size, shape, spacing, orientation, isMultiple, selection }}
      >
        {children}
      </ToggleGroupContext.Provider>
    </ToggleGroupPrimitive>
  )
}

function ToggleGroupItem({
  className,
  children,
  value,
  variant = "default",
  size = "default",
  shape,
  ...props
}: TogglePrimitive.Props & VariantProps<typeof toggleVariants>) {
  const context = React.useContext(ToggleGroupContext)
  const itemValue = String(value ?? "")
  const pressed = context.selection?.includes(itemValue) ?? false
  const singleRadio = context.isMultiple === false

  return (
    <TogglePrimitive
      data-slot="toggle-group-item"
      data-variant={context.variant || variant}
      data-size={context.size || size}
      data-spacing={context.spacing}
      value={value}
      className={cn(
        "shrink-0 group-data-[spacing=0]/toggle-group:rounded-none group-data-[spacing=0]/toggle-group:px-2 focus:z-10 focus-visible:z-10 group-data-[spacing=0]/toggle-group:has-data-[icon=inline-end]:pr-1.5 group-data-[spacing=0]/toggle-group:has-data-[icon=inline-start]:pl-1.5 group-data-horizontal/toggle-group:data-[spacing=0]:first:rounded-l-md group-data-vertical/toggle-group:data-[spacing=0]:first:rounded-t-md group-data-horizontal/toggle-group:data-[spacing=0]:last:rounded-r-md group-data-vertical/toggle-group:data-[spacing=0]:last:rounded-b-md group-data-horizontal/toggle-group:data-[spacing=0]:data-[variant=outline]:border-l-0 group-data-vertical/toggle-group:data-[spacing=0]:data-[variant=outline]:border-t-0 group-data-horizontal/toggle-group:data-[spacing=0]:data-[variant=outline]:first:border-l group-data-vertical/toggle-group:data-[spacing=0]:data-[variant=outline]:first:border-t",
        toggleVariants({
          variant: context.variant || variant,
          size: context.size || size,
          shape: context.shape || shape,
        }),
        className
      )}
      {...props}
      role={singleRadio ? "radio" : props.role}
      aria-checked={singleRadio ? pressed : props["aria-checked"]}
      aria-pressed={singleRadio ? undefined : props["aria-pressed"]}
    >
      {children}
    </TogglePrimitive>
  )
}

export { ToggleGroup, ToggleGroupItem }