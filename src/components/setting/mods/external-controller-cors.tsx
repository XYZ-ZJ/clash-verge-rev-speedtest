import { Delete as DeleteIcon } from '@mui/icons-material'
import {
  alpha,
  Box,
  Button,
  Divider,
  List,
  ListItem,
  TextField,
  type Theme,
} from '@mui/material'
import { useLockFn, useRequest } from 'ahooks'
import { forwardRef, useImperativeHandle, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'

import { BaseDialog, Switch } from '@/components/base'
import { useClash } from '@/hooks/use-clash'
import { restartCore } from '@/services/cmds'
import { mutate } from '@/services/mutate'
import { showNotice } from '@/services/notice-service'

// Development origins must never be persisted into production configuration.
const DEV_URLS = import.meta.env.DEV
  ? ['tauri://localhost', 'http://tauri.localhost', 'http://localhost:3000']
  : ['tauri://localhost', 'http://tauri.localhost']

const getFullOrigins = (origins: string[]) => {
  const allOrigins = [...origins, ...DEV_URLS]
  const uniqueOrigins = [...new Set(allOrigins)]
  return uniqueOrigins
}

const filterBaseOriginsForUI = (origins: string[]) => {
  return origins.filter((origin: string) => !DEV_URLS.includes(origin.trim()))
}

const isValidCorsOrigin = (value: string): boolean => {
  const trimmed = value.trim()
  if (!trimmed) return false
  if (trimmed === '*') return true

  try {
    const url = new URL(trimmed)
    if (url.protocol !== 'http:' && url.protocol !== 'https:') {
      return false
    }
    if (url.username || url.password || url.search || url.hash) {
      return false
    }
    return url.pathname === '/' && !trimmed.endsWith('/')
  } catch {
    return false
  }
}

const buttonStyle = (theme: Theme) => ({
  borderRadius: '8px',
  textTransform: 'none',
  boxShadow: `0 2px 4px ${alpha(theme.palette.common.black, 0.1)}`,
  transition: 'all 0.3s ease',
  '&:hover': {
    boxShadow: `0 4px 8px ${alpha(theme.palette.common.black, 0.15)}`,
    transform: 'translateY(-1px)',
  },
  '&:active': {
    transform: 'translateY(0)',
  },
})

const addButtonStyle = (theme: Theme) => {
  const base = buttonStyle(theme)
  return {
    ...base,
    backgroundColor: theme.palette.success.main,
    color: theme.palette.success.contrastText,
    '&:hover': {
      ...base['&:hover'],
      backgroundColor: theme.palette.success.dark,
    },
  }
}

const deleteButtonStyle = (theme: Theme) => {
  const base = buttonStyle(theme)
  return {
    ...base,
    backgroundColor: theme.palette.error.main,
    color: theme.palette.error.contrastText,
    '&:hover': {
      ...base['&:hover'],
      backgroundColor: theme.palette.error.dark,
    },
  }
}

interface ClashHeaderConfigingRef {
  open: () => void
  close: () => void
}

interface AllowOriginItem {
  key: number
  value: string
}

export const HeaderConfiguration = forwardRef<ClashHeaderConfigingRef>(
  (props, ref) => {
    const { t } = useTranslation()
    const { clash, mutateClash, patchClash } = useClash()
    const [open, setOpen] = useState(false)

    const lastKeyRef = useRef(0) // Counter for unique item keys

    const [corsConfig, setCorsConfig] = useState<{
      allowPrivateNetwork: boolean
      allowOrigins: AllowOriginItem[]
    }>(() => {
      const cors = clash?.['external-controller-cors']
      const origins = cors?.['allow-origins'] ?? []
      return {
        allowPrivateNetwork: cors?.['allow-private-network'] ?? true,
        allowOrigins: filterBaseOriginsForUI(origins).map((origin) => {
          lastKeyRef.current += 1
          return { key: lastKeyRef.current, value: origin }
        }),
      }
    })

    const handleCorsConfigChange = (
      key: 'allowPrivateNetwork' | 'allowOrigins',
      value: boolean | AllowOriginItem[],
    ) => {
      setCorsConfig((prev) => ({
        ...prev,
        [key]: value,
      }))
    }

    const handleAddOrigin = () => {
      lastKeyRef.current += 1
      handleCorsConfigChange('allowOrigins', [
        ...corsConfig.allowOrigins,
        { key: lastKeyRef.current, value: '' },
      ])
    }

    const handleUpdateOrigin = (index: number, value: string) => {
      const newOrigins = [...corsConfig.allowOrigins]
      newOrigins[index] = { ...newOrigins[index], value }
      handleCorsConfigChange('allowOrigins', newOrigins)
    }

    const handleDeleteOrigin = (index: number) => {
      const newOrigins = [...corsConfig.allowOrigins]
      newOrigins.splice(index, 1)
      handleCorsConfigChange('allowOrigins', newOrigins)
    }

    const { loading, run: saveConfig } = useRequest(
      async (trimmedOrigins: string[]) => {
        const fullOrigins = getFullOrigins(trimmedOrigins)

        await patchClash({
          'external-controller-cors': {
            'allow-private-network': corsConfig.allowPrivateNetwork,
            'allow-origins': fullOrigins,
          },
        })
        await mutate(() => restartCore(), {
          id: 'restart-core',
          errorNotice: false,
        })
        await mutateClash()
      },
      {
        manual: true,
        onSuccess: () => {
          setOpen(false)
          showNotice.success('shared.feedback.notifications.common.saveSuccess')
        },
        onError: () => {
          showNotice.error('shared.feedback.notifications.common.saveFailed')
        },
      },
    )

    useImperativeHandle(ref, () => ({
      open: () => {
        const cors = clash?.['external-controller-cors']
        const origins = cors?.['allow-origins'] ?? []
        lastKeyRef.current = 0
        setCorsConfig({
          allowPrivateNetwork: cors?.['allow-private-network'] ?? true,
          allowOrigins: filterBaseOriginsForUI(origins).map((origin) => {
            lastKeyRef.current += 1
            return { key: lastKeyRef.current, value: origin }
          }),
        })
        setOpen(true)
      },
      close: () => setOpen(false),
    }))

    const handleSave = useLockFn(async () => {
      const trimmedOrigins = corsConfig.allowOrigins
        .map((origin) => origin.value.trim())
        .filter(Boolean)
      if (trimmedOrigins.some((origin) => !isValidCorsOrigin(origin))) {
        showNotice.error('settings.sections.externalCors.placeholders.origin')
        return
      }
      await saveConfig(trimmedOrigins)
    })

    return (
      <BaseDialog
        open={open}
        title={t('settings.sections.externalCors.title')}
        contentSx={{ width: 500 }}
        okBtn={loading ? t('shared.statuses.saving') : t('shared.actions.save')}
        cancelBtn={t('shared.actions.cancel')}
        onClose={() => setOpen(false)}
        onCancel={() => setOpen(false)}
        onOk={handleSave}
      >
        <List sx={{ width: '90%', padding: 2 }}>
          <ListItem sx={{ padding: '8px 0' }}>
            <Box
              sx={{
                display: 'flex',
                justifyContent: 'space-between',
                alignItems: 'center',
                width: '100%',
              }}
            >
              <span style={{ fontWeight: 'normal' }}>
                {t('settings.sections.externalCors.fields.allowPrivateNetwork')}
              </span>
              <Switch
                edge="end"
                checked={corsConfig.allowPrivateNetwork}
                onChange={(e) =>
                  handleCorsConfigChange(
                    'allowPrivateNetwork',
                    e.target.checked,
                  )
                }
              />
            </Box>
          </ListItem>

          <Divider sx={{ my: 2 }} />

          <ListItem sx={{ padding: '8px 0' }}>
            <div style={{ width: '100%' }}>
              <div style={{ marginBottom: 8, fontWeight: 'bold' }}>
                {t('settings.sections.externalCors.fields.allowedOrigins')}
              </div>
              {corsConfig.allowOrigins.map(({ key, value: origin }, index) => {
                const isInvalid =
                  origin.trim() !== '' && !isValidCorsOrigin(origin)
                return (
                  <Box
                    key={key}
                    sx={{
                      display: 'flex',
                      alignItems: 'flex-start',
                      mb: 1,
                    }}
                  >
                    <TextField
                      fullWidth
                      size="small"
                      sx={{ fontSize: 14, mr: 2 }}
                      value={origin}
                      error={isInvalid}
                      helperText={
                        isInvalid
                          ? t(
                              'settings.sections.externalCors.placeholders.origin',
                            )
                          : undefined
                      }
                      onChange={(e) =>
                        handleUpdateOrigin(index, e.target.value)
                      }
                      placeholder={t(
                        'settings.sections.externalCors.placeholders.origin',
                      )}
                      slotProps={{ htmlInput: { style: { fontSize: 14 } } }}
                    />
                    <Button
                      variant="contained"
                      color="error"
                      size="small"
                      onClick={() => handleDeleteOrigin(index)}
                      disabled={corsConfig.allowOrigins.length <= 0}
                      sx={deleteButtonStyle}
                    >
                      <DeleteIcon fontSize="small" />
                    </Button>
                  </Box>
                )
              })}
              <Button
                variant="contained"
                size="small"
                onClick={handleAddOrigin}
                sx={addButtonStyle}
              >
                {t('settings.sections.externalCors.actions.add')}
              </Button>

              <Box
                sx={(theme) => ({
                  mt: 1.5,
                  p: 1,
                  backgroundColor: theme.palette.action.hover,
                  borderRadius: 1,
                })}
              >
                <Box
                  sx={{
                    color: 'text.secondary',
                    fontSize: 12,
                    fontStyle: 'italic',
                  }}
                >
                  {t('settings.sections.externalCors.messages.alwaysIncluded', {
                    urls: DEV_URLS.join(', '),
                  })}
                </Box>
              </Box>
            </div>
          </ListItem>
        </List>
      </BaseDialog>
    )
  },
)
