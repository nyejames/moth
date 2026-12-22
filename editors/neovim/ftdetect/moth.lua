require('moth.injections').register()

local moth_filetypes = { moth = true, mtf = true, mon = true }

-- Let user filename, extension and pattern rules win, but match our suffixes
-- before Neovim guesses a filetype from the file's contents.
vim.filetype.add({
  pattern = {
    ['.*%.(m[onthf]+)'] = {
      function(_, buf, suffix)
        if not moth_filetypes[suffix] then
          return
        end
        if buf >= 0 and vim.bo[buf].filetype ~= '' then
          return vim.bo[buf].filetype
        end
        return suffix
      end,
      { priority = -math.huge },
    },
  },
})
