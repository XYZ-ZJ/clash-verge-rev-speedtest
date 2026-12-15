import { Box, Button, Input, Switch, Typography } from '@mui/material'
import { forwardRef, useImperativeHandle, useState } from 'react'
import { useTranslation } from 'react-i18next'

import { BaseDialog, DialogRef } from '@/components/base'
import type { IpRiskKeyStatus, RiskSourceId } from '@/services/bindings'
import { getIpRiskKeyStatus, setIpRiskApiKey } from '@/services/cmds'
import {
  ALL_RISK_SOURCES,
  RISK_SOURCE_LABELS,
  isRiskSourceEnabled,
  setRiskSourceEnabled,
} from '@/services/ip-risk'

// BYOK management for the five native IP risk sources. Each source has an
// enable toggle plus a masked key status with Save / Clear actions.
export const IpRiskKeysViewer = forwardRef<DialogRef>((_, ref) => {
  const { t } = useTranslation()
  const [open, setOpen] = useState(false)
  const [loading, setLoading] = useState(false)
  const [statuses, setStatuses] = useState<IpRiskKeyStatus[]>([])
  const [keyInputs, setKeyInputs] = useState<
    Partial<Record<RiskSourceId, string>>
  >({})
  const [sourceToggles, setSourceToggles] = useState<
    Partial<Record<RiskSourceId, boolean>>
  >({})

  const refreshStatus = async () => {
    try {
      setStatuses(await getIpRiskKeyStatus())
    } catch {
      // A failed status refresh must not block the dialog.
      setStatuses([])
    }
  }

  useImperativeHandle(ref, () => ({
    open: () => {
      setOpen(true)
      setLoading(true)
      setKeyInputs({})
      setSourceToggles(
        Object.fromEntries(
          ALL_RISK_SOURCES.map((id) => [id, isRiskSourceEnabled(id)]),
        ),
      )
      refreshStatus().finally(() => setLoading(false))
    },
    close: () => setOpen(false),
  }))

  const handleSave = async (source: RiskSourceId) => {
    const key = (keyInputs[source] ?? '').trim()
    if (!key) return
    await setIpRiskApiKey(source, key)
    setKeyInputs((prev) => ({ ...prev, [source]: '' }))
    await refreshStatus()
  }

  const handleClear = async (source: RiskSourceId) => {
    await setIpRiskApiKey(source, '')
    setKeyInputs((prev) => ({ ...prev, [source]: '' }))
    await refreshStatus()
  }

  if (!open) return null

  return (
    <BaseDialog
      open={open}
      title={t('settings.components.verge.basic.ipRiskKeys.title')}
      disableFooter
      onClose={() => setOpen(false)}
      cancelBtn={t('shared.actions.close')}
      onCancel={() => setOpen(false)}
      contentSx={{
        minWidth: 420,
        display: 'flex',
        flexDirection: 'column',
        gap: 1.5,
      }}
      loading={loading}
    >
      {ALL_RISK_SOURCES.map((source) => {
        const status = statuses.find((s) => s.source === source)
        return (
          <Box
            key={source}
            sx={{
              display: 'flex',
              flexDirection: 'column',
              gap: 0.6,
              pb: 1.5,
              borderBottom: 1,
              borderColor: 'divider',
              '&:last-of-type': { pb: 0, borderBottom: 0 },
            }}
          >
            <Box
              sx={{
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'space-between',
              }}
            >
              <Box>
                <Typography variant="body2" sx={{ fontWeight: 600 }}>
                  {RISK_SOURCE_LABELS[source]}
                </Typography>
                <Typography
                  variant="caption"
                  color="text.secondary"
                  sx={{ display: 'block' }}
                >
                  {source === 'dbip'
                    ? t('settings.components.verge.basic.ipRiskKeys.dbipHint')
                    : status?.configured
                      ? status.masked ||
                        t(
                          'settings.components.verge.basic.ipRiskKeys.configured',
                        )
                      : t(
                          'settings.components.verge.basic.ipRiskKeys.notConfigured',
                        )}
                </Typography>
              </Box>
              <Switch
                size="small"
                checked={sourceToggles[source] ?? true}
                onChange={(e) => {
                  setSourceToggles((prev) => ({
                    ...prev,
                    [source]: e.target.checked,
                  }))
                  setRiskSourceEnabled(source, e.target.checked)
                }}
              />
            </Box>
            <Box sx={{ display: 'flex', gap: 1 }}>
              <Input
                size="small"
                type="password"
                placeholder={t(
                  'settings.components.verge.basic.ipRiskKeys.keyPlaceholder',
                )}
                value={keyInputs[source] ?? ''}
                onChange={(e) =>
                  setKeyInputs((prev) => ({
                    ...prev,
                    [source]: e.target.value,
                  }))
                }
                sx={{ flex: 1 }}
              />
              <Button
                size="small"
                variant="contained"
                disabled={!(keyInputs[source] ?? '').trim()}
                onClick={() => handleSave(source)}
              >
                {t('shared.actions.save')}
              </Button>
              <Button
                size="small"
                variant="outlined"
                disabled={!status?.configured}
                onClick={() => handleClear(source)}
              >
                {t('shared.actions.clear')}
              </Button>
            </Box>
          </Box>
        )
      })}
    </BaseDialog>
  )
})
