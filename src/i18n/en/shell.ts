import type { Messages } from '../types'

const shell: Messages['shell'] = {
  connectionFailed: (name) => `Failed to connect to ${name}`,
}

export default shell
