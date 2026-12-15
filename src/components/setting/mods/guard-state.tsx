import {
  type ChangeEvent,
  createElement,
  isValidElement,
  type ReactNode,
  useEffect,
  useRef,
} from 'react'

import noop from '@/utils/noop'

interface Props<Value> {
  value?: Value
  valueProps?: string
  onChangeProps?: string
  waitTime?: number
  onChange?: (value: Value) => void
  onFormat?: (event: ChangeEvent<HTMLInputElement>, checked: boolean) => Value
  onGuard?: (value: Value, oldValue: Value) => Promise<void>
  onCatch?: (error: Error) => void
  children: ReactNode
}

export function GuardState<T>(props: Props<T>) {
  const {
    value,
    children,
    valueProps = 'value',
    onChangeProps = 'onChange',
    waitTime = 0, // debounce wait time default 0
    onGuard = noop,
    onCatch = noop,
    onChange = noop,
    onFormat,
  } = props

  const lockRef = useRef(false)
  const saveRef = useRef(value)
  const lastRef = useRef(0)
  const timeRef = useRef<ReturnType<typeof setTimeout> | undefined>(undefined)
  const mountedRef = useRef(true)

  useEffect(() => {
    mountedRef.current = true
    return () => {
      mountedRef.current = false
      if (timeRef.current !== undefined) {
        clearTimeout(timeRef.current)
        timeRef.current = undefined
      }
    }
  }, [])

  if (!isValidElement(children)) {
    return children
  }

  const childProps = { ...(children.props as Record<string, unknown>) }

  childProps[valueProps] = value
  childProps[onChangeProps] = async (
    event: ChangeEvent<HTMLInputElement>,
    checked: boolean,
  ) => {
    if (waitTime <= 0 && lockRef.current) return

    try {
      const newValue = onFormat ? onFormat(event, checked) : (event as T)
      onChange(newValue)

      const now = Date.now()

      if (waitTime <= 0 || now - lastRef.current >= waitTime) {
        saveRef.current = value
      }

      lastRef.current = now

      if (waitTime <= 0) {
        lockRef.current = true
        try {
          await onGuard(newValue, value!)
        } finally {
          lockRef.current = false
        }
      } else {
        if (timeRef.current !== undefined) {
          clearTimeout(timeRef.current)
        }

        timeRef.current = setTimeout(async () => {
          timeRef.current = undefined
          if (!mountedRef.current || lockRef.current) return
          lockRef.current = true
          try {
            await onGuard(newValue, saveRef.current!)
          } catch (err) {
            if (mountedRef.current) {
              onChange(saveRef.current!)
              onCatch(err as Error)
            }
          } finally {
            lockRef.current = false
          }
        }, waitTime)
      }
    } catch (err) {
      onChange(saveRef.current!)
      onCatch(err as Error)
      lockRef.current = false
    }
  }
  const { children: nestedChildren, ...restProps } = childProps

  return createElement(children.type, restProps, nestedChildren as ReactNode)
}
